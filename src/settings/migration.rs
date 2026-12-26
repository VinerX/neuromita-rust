use super::{
    GuideLevel, Language, SettingsRepository, SettingsTransfer, SettingsTransferError,
    StoredSettings, Volume,
};
use crate::migration::{Migration, MigrationError, StartupMigration};
use serde::{
    Deserialize, Deserializer,
    de::{MapAccess, Visitor},
};
use std::{collections::BTreeMap, fmt, sync::Arc};

/// Strict settings decoder with a single boundary conversion for retired speech IDs.
pub struct RustSettingsMigration;
impl Migration<&[u8]> for RustSettingsMigration {
    type Output = StoredSettings;
    type Error = SettingsTransferError;
    fn migrate(&self, bytes: &[u8]) -> Result<StoredSettings, SettingsTransferError> {
        let document: serde_json::Value = serde_json::from_slice(bytes)
            .map_err(|e| SettingsTransferError::MalformedJson(e.to_string()))?;
        let object = document.as_object().ok_or_else(|| {
            SettingsTransferError::NotFullSettingsTransfer("expected an envelope object".into())
        })?;
        for field in ["revision", "settings"] {
            if !object.contains_key(field) {
                return Err(SettingsTransferError::NotFullSettingsTransfer(format!(
                    "missing {field}"
                )));
            }
        }
        let speech = &document["settings"]["speech"];
        let has_retired_ids = speech["tts"].get("local_model_id").is_some()
            || speech["asr"].get("recognizer_id").is_some();
        let stored: StoredSettings = if has_retired_ids {
            let UniqueJson(mut document) = serde_json::from_slice(bytes)
                .map_err(|e| SettingsTransferError::InvalidEnvelope(e.to_string()))?;
            normalize_speech_ids(&mut document)?;
            serde_json::from_value(document)
        } else {
            serde_json::from_slice(bytes)
        }
        .map_err(|e| SettingsTransferError::InvalidEnvelope(e.to_string()))?;
        stored
            .settings
            .validate()
            .map_err(|e| SettingsTransferError::InvalidValue(e.to_string()))?;
        Ok(stored)
    }
}

fn normalize_speech_ids(document: &mut serde_json::Value) -> Result<(), SettingsTransferError> {
    let speech = &mut document["settings"]["speech"];
    for (preferences, retired, selection) in [
        ("tts", "local_model_id", "tts_model"),
        ("asr", "recognizer_id", "asr_model"),
    ] {
        let Some(value) = speech[preferences]
            .as_object_mut()
            .and_then(|object| object.remove(retired))
        else {
            continue;
        };
        let id = value.as_str().filter(|id| id.len() <= 128).ok_or_else(|| {
            SettingsTransferError::InvalidValue(format!(
                "invalid retired speech identifier {retired}"
            ))
        })?;
        if !speech[selection].is_null() {
            if speech[selection]["model_id"].as_str() != Some(id) {
                return Err(SettingsTransferError::InvalidValue(format!(
                    "speech model identity conflicts with retired {retired}"
                )));
            }
        } else if !id.is_empty() {
            // A bare ID never identified a runnable worker. Preserve None, not an inferred selection.
            tracing::warn!(
                service = preferences,
                "Retired speech model label has no typed selection; select an installed model explicitly"
            );
        }
    }
    Ok(())
}

/// The boundary rewrite must not hide duplicate fields that the typed decoder would reject.
struct UniqueJson(serde_json::Value);
impl<'de> Deserialize<'de> for UniqueJson {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::SeqAccess;
        use serde_json::Value;
        struct Unique;
        impl<'de> Visitor<'de> for Unique {
            type Value = UniqueJson;
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("JSON without duplicate object keys")
            }
            fn visit_bool<E: serde::de::Error>(self, value: bool) -> Result<Self::Value, E> {
                Ok(UniqueJson(Value::Bool(value)))
            }
            fn visit_i64<E: serde::de::Error>(self, value: i64) -> Result<Self::Value, E> {
                Ok(UniqueJson(value.into()))
            }
            fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<Self::Value, E> {
                Ok(UniqueJson(value.into()))
            }
            fn visit_f64<E: serde::de::Error>(self, value: f64) -> Result<Self::Value, E> {
                Ok(UniqueJson(value.into()))
            }
            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                Ok(UniqueJson(value.into()))
            }
            fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(UniqueJson(Value::Null))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut access: A) -> Result<Self::Value, A::Error> {
                let mut values = Vec::new();
                while let Some(UniqueJson(value)) = access.next_element()? {
                    values.push(value);
                }
                Ok(UniqueJson(Value::Array(values)))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<Self::Value, A::Error> {
                let mut values = serde_json::Map::new();
                while let Some((key, UniqueJson(value))) =
                    access.next_entry::<String, UniqueJson>()?
                {
                    if values.insert(key.clone(), value).is_some() {
                        return Err(serde::de::Error::custom(format!(
                            "duplicate JSON field {key}"
                        )));
                    }
                }
                Ok(UniqueJson(Value::Object(values)))
            }
        }
        deserializer.deserialize_any(Unique)
    }
}

/// A selective, read-only preview of an existing Python `Settings/settings.json`.
/// Unmapped keys are never interpreted as default values or silently discarded.
#[derive(Debug, Clone)]
pub struct PythonSettingsPreview {
    pub prompt_sets: BTreeMap<crate::identity::CharacterId, Option<String>>,
    pub transfer: SettingsTransfer,
    pub imported_keys: Vec<String>,
    pub skipped_keys: Vec<String>,
    pub changed: bool,
}

pub struct PythonSettingsMigration;
impl PythonSettingsMigration {
    pub fn preview(
        &self,
        bytes: &[u8],
        current: &StoredSettings,
    ) -> Result<PythonSettingsPreview, SettingsTransferError> {
        let preview = self.preview_fields(bytes, current)?;
        if preview.imported_keys.is_empty() {
            return Err(SettingsTransferError::NotFullSettingsTransfer(
                "no supported Python settings keys were found".into(),
            ));
        }
        Ok(preview)
    }

    pub(super) fn preview_fields(
        &self,
        bytes: &[u8],
        current: &StoredSettings,
    ) -> Result<PythonSettingsPreview, SettingsTransferError> {
        if bytes.len() > 8 * 1024 * 1024 {
            return Err(SettingsTransferError::InvalidValue(
                "Python settings exceed the 8 MiB import limit".into(),
            ));
        }
        let PythonSettingsObject(object) = serde_json::from_slice(bytes)
            .map_err(|error| SettingsTransferError::MalformedJson(error.to_string()))?;
        if object.contains_key("settings") && object.contains_key("revision") {
            return Err(SettingsTransferError::NotFullSettingsTransfer(
                "this is a Rust settings envelope, not Python settings".into(),
            ));
        }
        let mut proposed = current.clone();
        let mut prompt_sets = BTreeMap::new();
        let mut imported_keys = Vec::new();
        let mut skipped_keys = Vec::new();
        for (key, value) in &object {
            match key.as_str() {
                "LANGUAGE" => {
                    let code = value
                        .as_str()
                        .ok_or_else(|| invalid_python(key, "expected RU or EN"))?;
                    proposed.settings.interface.language = match code.to_ascii_uppercase().as_str()
                    {
                        "RU" => Language::Russian,
                        "EN" => Language::English,
                        _ => return Err(invalid_python(key, "only RU and EN are supported")),
                    };
                }
                "HIDE_PRIVATE" => {
                    proposed.settings.interface.hide_private = python_bool(key, value)?;
                }
                "REMINDERS_ENABLED" => {
                    proposed.settings.reminders.enabled = python_bool(key, value)?;
                }
                "ASR_INPUT_MODE" => {
                    proposed.settings.speech.asr.input_mode = match value.as_str() {
                        Some("radio") => "radio",
                        Some("ptt") => "push_to_talk",
                        Some("vad") => "continuous",
                        _ => {
                            skipped_keys.push(key.clone());
                            continue;
                        }
                    }
                    .into();
                }
                "MIC_MUTE_WHILE_SPEAKING" => {
                    proposed.settings.speech.asr.pause_while_speaking = python_bool(key, value)?;
                }
                "USE_VOICEOVER" => {
                    proposed.settings.voice.in_game = python_bool(key, value)?;
                }
                "VOICEOVER_LOCAL_CHAT" => {
                    proposed.settings.voice.in_launcher = python_bool(key, value)?
                        && object
                            .get("USE_VOICEOVER")
                            .map(|v| python_bool("USE_VOICEOVER", v))
                            .transpose()?
                            .unwrap_or(true);
                }
                "SILERO_TIME" | "TG_MIN_REQUEST_INTERVAL" => {
                    let seconds = python_u64(value, key, "expected whole seconds");
                    let minimum = u64::from(key == "SILERO_TIME");
                    let Some(seconds) = seconds.ok().filter(|n| (minimum..=600).contains(n)) else {
                        skipped_keys.push(key.clone());
                        continue;
                    };
                    let tts = &mut proposed.settings.speech.tts;
                    if key == "SILERO_TIME" {
                        tts.telegram_wait_seconds = seconds as u16;
                    } else {
                        tts.telegram_interval_seconds = seconds as u16;
                    }
                }
                "MEMORY_FORGET_USE_RETRIEVAL" => {
                    proposed.settings.memory.forget_use_retrieval = python_bool(key, value)?;
                }
                "MEMORY_CAPACITY" => {
                    let Some(n) = python_u64(value, key, "expected whole count")
                        .ok()
                        .and_then(|n| u16::try_from(n).ok())
                        .filter(|n| super::MemorySettings::CAPACITY_RANGE.contains(n))
                    else {
                        skipped_keys.push(key.clone());
                        continue;
                    };
                    proposed.settings.memory.apply_python_capacity(n);
                }
                "MODEL_MESSAGE_LIMIT"
                | "RAG_MAX_RESULTS"
                | "RAG_CLIP_MAX_CHARS"
                | "RAG_QUERY_TAIL_MESSAGES"
                | "RAG_QUERY_TAIL_MAX_CHARS"
                | "RAG_QUERY_TAIL_ROLE_FILTER" => {
                    let inactive = matches!(
                        key.as_str(),
                        "RAG_QUERY_TAIL_ROLE_FILTER" | "RAG_QUERY_TAIL_MAX_CHARS"
                    ) && object.get("RAG_QUERY_EMBED_MODE").is_some_and(|mode| {
                        !mode
                            .as_str()
                            .is_some_and(|s| s.trim().eq_ignore_ascii_case("weighted"))
                    });
                    if inactive
                        || !apply_python_retrieval(
                            &mut proposed.settings.history_generation,
                            key,
                            value,
                        )
                    {
                        skipped_keys.push(key.clone());
                        continue;
                    }
                }
                "MODEL_MESSAGE_ATTEMPTS_COUNT" => {
                    let Some(count) = python_u64(value, key, "expected whole attempts")
                        .ok()
                        .filter(|n| (1..=5).contains(n))
                    else {
                        skipped_keys.push(key.clone());
                        continue;
                    };
                    proposed.settings.dialogue.retries.attempts = count as u8;
                }
                "MODEL_MESSAGE_ATTEMPTS_TIME" | "LLM_MAX_RETRY_DELAY_SECONDS" => {
                    let Some(ms) = python_milliseconds(value) else {
                        skipped_keys.push(key.clone());
                        continue;
                    };
                    let policy = &mut proposed.settings.dialogue.retries;
                    policy.fixed_delay = true;
                    if key == "MODEL_MESSAGE_ATTEMPTS_TIME" {
                        policy.delay_ms = ms;
                    } else {
                        policy.max_delay_ms = ms;
                    }
                }
                "IMAGE_INLINE_DESCRIPTION" => {
                    proposed.settings.dialogue.image_inline_description = python_bool(key, value)?;
                }
                "HISTORY_IMAGE_DESCRIPTION_KEEP_RECENT" => {
                    let Some(count) = python_u64(value, key, "expected recent image count")
                        .ok()
                        .and_then(|n| u8::try_from(n).ok())
                        .filter(|n| super::DialogueSettings::HISTORY_IMAGE_KEEP_RECENT.contains(n))
                    else {
                        skipped_keys.push(key.clone());
                        continue;
                    };
                    proposed.settings.dialogue.history_image_keep_recent = count;
                }
                "IMAGE_QUALITY_REDUCTION_ENABLED" => {
                    proposed.settings.dialogue.image_quality.enabled = python_bool(key, value)?;
                }
                "IMAGE_QUALITY_REDUCTION_USE_PERCENTAGE" => {
                    proposed.settings.dialogue.image_quality.percentage = python_bool(key, value)?;
                }
                "IMAGE_QUALITY_REDUCTION_START_INDEX"
                | "IMAGE_QUALITY_REDUCTION_MIN_QUALITY"
                | "IMAGE_QUALITY_REDUCTION_DECREASE_RATE" => {
                    let quality = &mut proposed.settings.dialogue.image_quality;
                    let count = python_u64(value, key, "expected whole number")
                        .ok()
                        .and_then(|n| u32::try_from(n).ok());
                    match (key.as_str(), count) {
                        ("IMAGE_QUALITY_REDUCTION_START_INDEX", Some(n)) => quality.start = n,
                        ("IMAGE_QUALITY_REDUCTION_MIN_QUALITY", Some(n @ 0..=100)) => {
                            quality.minimum = n as u8
                        }
                        ("IMAGE_QUALITY_REDUCTION_DECREASE_RATE", Some(n @ 1..=100)) => {
                            quality.step = n as u8
                        }
                        _ => {
                            skipped_keys.push(key.clone());
                            continue;
                        }
                    }
                }
                "IMAGE_DESCRIPTION_DETAIL" => {
                    use super::ImageDescriptionDetail::*;
                    proposed.settings.dialogue.image_description_detail = match value
                        .as_str()
                        .unwrap_or_default()
                        .trim()
                        .to_ascii_lowercase()
                        .as_str()
                    {
                        "brief" => Brief,
                        "normal" => Normal,
                        "detailed" => Detailed,
                        _ => {
                            skipped_keys.push(key.clone());
                            continue;
                        }
                    };
                }
                "CURRENT_STATE_GAP_ENABLED" => {
                    proposed.settings.dialogue.timing.current_gap = python_bool(key, value)?;
                }
                "HISTORY_TIME_GAP_MARKERS" => {
                    proposed.settings.dialogue.timing.history_markers = python_bool(key, value)?;
                }
                "HISTORY_TIME_GAP_MIN_MINUTES" => {
                    let Some(minutes) = python_u64(value, key, "expected whole minutes")
                        .ok()
                        .and_then(|n| u32::try_from(n).ok())
                    else {
                        skipped_keys.push(key.clone());
                        continue;
                    };
                    proposed.settings.dialogue.timing.minimum_minutes = minutes;
                }
                "RAG_CONTINUITY_ENABLED" => {
                    proposed.settings.history_generation.continuity.enabled =
                        python_bool(key, value)?;
                }
                "RAG_CONTINUITY_TURNS" | "RAG_CONTINUITY_MAX_RECORDS" => {
                    let turns = key == "RAG_CONTINUITY_TURNS";
                    let max = if turns {
                        super::HistoryContinuity::MAX_TURNS
                    } else {
                        super::HistoryContinuity::MAX_RECORDS
                    };
                    let Some(count) = python_u64(value, key, "expected whole count")
                        .ok()
                        .filter(|n| (1..=u64::from(max)).contains(n))
                    else {
                        skipped_keys.push(key.clone());
                        continue;
                    };
                    let continuity = &mut proposed.settings.history_generation.continuity;
                    if turns {
                        continuity.turns = count as u8;
                    } else {
                        continuity.max_records = count as u8;
                    }
                }
                "RAG_CONTINUITY_DECAY" => {
                    let percent = value
                        .as_f64()
                        .or_else(|| value.as_str()?.trim().parse().ok())
                        .map(|n| n * 100.0)
                        .filter(|n| (n.round() - n).abs() < 1e-9)
                        .filter(|n| {
                            (f64::from(super::HistoryContinuity::MIN_DECAY)
                                ..=f64::from(super::HistoryContinuity::MAX_DECAY))
                                .contains(&n.round())
                        });
                    let Some(percent) = percent else {
                        skipped_keys.push(key.clone());
                        continue;
                    };
                    proposed
                        .settings
                        .history_generation
                        .continuity
                        .decay_percent = percent.round() as u8;
                }
                "VOICE_LANGUAGE" => {
                    let language = value
                        .as_str()
                        .ok_or_else(|| invalid_python(key, "expected ru or en"))?
                        .trim()
                        .to_ascii_lowercase();
                    if !matches!(language.as_str(), "ru" | "en") {
                        return Err(invalid_python(key, "only ru and en are supported"));
                    }
                    proposed.settings.speech.tts.local_language = language;
                }
                "LOCAL_VOICE_LOAD_LAST" => {
                    proposed.settings.speech.tts.local_auto_load = python_bool(key, value)?;
                }
                "LOCAL_VOICE_INIT_ON_REQUEST" => {
                    proposed.settings.speech.tts.local_lazy_init = python_bool(key, value)?;
                }
                "GUIDE_LEVEL" => {
                    proposed.settings.onboarding.guide_level = match value.as_str() {
                        Some("basic") => GuideLevel::Basic,
                        Some("advanced") => GuideLevel::Advanced,
                        Some("full") => GuideLevel::Full,
                        _ => {
                            return Err(invalid_python(key, "expected basic, advanced or full"));
                        }
                    };
                }
                "EULA_ACCEPTED" => {
                    proposed.settings.onboarding.eula_accepted = value
                        .as_bool()
                        .ok_or_else(|| invalid_python(key, "expected boolean"))?;
                }
                "CHAT_FONT_SIZE" => {
                    let size = python_u64(value, key, "expected integer in range 6..=96")?;
                    proposed.settings.interface.font_size = u16::try_from(size)
                        .ok()
                        .filter(|size| (6..=96).contains(size))
                        .ok_or_else(|| invalid_python(key, "expected integer in range 6..=96"))?;
                }
                "CHAT_MAX_BUBBLE_WIDTH" => {
                    let width = python_u64(value, key, "expected integer in range 0..=8192")?;
                    proposed
                        .settings
                        .interface
                        .chat_presentation
                        .max_bubble_width = u16::try_from(width)
                        .ok()
                        .filter(|v| *v <= 8192)
                        .ok_or_else(|| invalid_python(key, "expected integer in range 0..=8192"))?;
                }
                "SHOW_CHAT_TIMESTAMPS" => {
                    proposed
                        .settings
                        .interface
                        .chat_presentation
                        .show_timestamps = python_bool(key, value)?;
                }
                "SHOW_SYSTEM_MESSAGES" => {
                    proposed
                        .settings
                        .interface
                        .chat_presentation
                        .show_system_messages = python_bool(key, value)?;
                }
                "STRUCTURED_EXPANDED_DEFAULT" => {
                    proposed
                        .settings
                        .interface
                        .chat_presentation
                        .structured_expanded_by_default = python_bool(key, value)?;
                }
                "ENABLE_GAMES" => proposed.settings.minigames.enabled = python_bool(key, value)?,
                "ALLOW_GAMES_WHEN_CONNECTED" => {
                    proposed.settings.minigames.allow_with_unity = python_bool(key, value)?
                }
                "ENABLE_GAME_CHESS" => proposed.settings.minigames.chess = python_bool(key, value)?,
                "ENABLE_GAME_SEABATTLE" => {
                    proposed.settings.minigames.sea_battle = python_bool(key, value)?
                }
                "SCREEN_CAPTURE_INTERVAL" | "CAMERA_CAPTURE_INTERVAL" => {
                    let seconds = value
                        .as_f64()
                        .or_else(|| value.as_str()?.trim().parse::<f64>().ok())
                        .filter(|seconds| seconds.is_finite() && (0.1..=60.0).contains(seconds))
                        .ok_or_else(|| {
                            invalid_python(key, "expected interval from 0.1 to 60 seconds")
                        })?;
                    let milliseconds = (seconds * 1000.0).round() as u32;
                    if key == "SCREEN_CAPTURE_INTERVAL" {
                        proposed.settings.capture.interval_ms = milliseconds;
                    } else {
                        proposed.settings.capture.camera.interval_ms = milliseconds;
                    }
                }
                "SCREEN_CAPTURE_QUALITY" | "CAMERA_CAPTURE_QUALITY" => {
                    let quality = python_u64(value, key, "expected JPEG quality from 1 to 100")?;
                    let quality = u8::try_from(quality)
                        .ok()
                        .filter(|v| (1..=100).contains(v))
                        .ok_or_else(|| {
                            invalid_python(key, "expected JPEG quality from 1 to 100")
                        })?;
                    if key == "SCREEN_CAPTURE_QUALITY" {
                        proposed.settings.capture.jpeg_quality = quality;
                        proposed.settings.dialogue.image_quality.initial = quality;
                    } else {
                        proposed.settings.capture.camera.jpeg_quality = quality;
                    }
                }
                "SCREEN_CAPTURE_WIDTH"
                | "SCREEN_CAPTURE_HEIGHT"
                | "CAMERA_CAPTURE_WIDTH"
                | "CAMERA_CAPTURE_HEIGHT" => {
                    let dimension = python_u64(value, key, "expected dimensions from 2 to 4096")?;
                    let dimension = u16::try_from(dimension)
                        .ok()
                        .filter(|v| (2..=4096).contains(v))
                        .ok_or_else(|| invalid_python(key, "expected dimensions from 2 to 4096"))?;
                    let size = if key.starts_with("SCREEN_") {
                        &mut proposed.settings.capture.screen_size
                    } else {
                        &mut proposed.settings.capture.camera.size
                    };
                    if key.ends_with("_WIDTH") {
                        size.width = dimension;
                    } else {
                        size.height = dimension;
                    }
                }
                "VOICEOVER_LOCAL_VOLUME" => {
                    let volume = python_u64(value, key, "expected integer in range 0..=100")?;
                    let volume = u8::try_from(volume)
                        .map_err(|_| invalid_python(key, "expected integer in range 0..=100"))?;
                    proposed.settings.voice.volume = Volume::new(volume)
                        .map_err(|_| invalid_python(key, "expected integer in range 0..=100"))?;
                }
                _ if key.starts_with("PROMPT_SET_") => {
                    let character_name = &key["PROMPT_SET_".len()..];
                    if let Some(character) = crate::identity::CharacterId::parse(character_name) {
                        let set = if value.is_null() {
                            ""
                        } else {
                            value
                                .as_str()
                                .ok_or_else(|| invalid_python(key, "expected prompt-set name"))?
                        };
                        if set.is_empty() {
                            prompt_sets.insert(character, None);
                        } else {
                            crate::prompt_contract::validate_set_name(set)
                                .map_err(|_| invalid_python(key, "invalid prompt-set name"))?;
                            prompt_sets.insert(character, Some(set.into()));
                        }
                    } else {
                        skipped_keys.push(key.clone());
                        continue;
                    }
                }
                _ => {
                    skipped_keys.push(key.clone());
                    continue;
                }
            }
            imported_keys.push(key.clone());
        }
        proposed
            .settings
            .validate()
            .map_err(|error| SettingsTransferError::InvalidValue(error.to_string()))?;
        let changed = proposed.settings != current.settings;
        Ok(PythonSettingsPreview {
            prompt_sets,
            transfer: SettingsTransfer::new(proposed)?,
            imported_keys,
            skipped_keys,
            changed,
        })
    }
}

struct PythonSettingsObject(BTreeMap<String, serde_json::Value>);

impl<'de> Deserialize<'de> for PythonSettingsObject {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct FlatObject;
        impl<'de> Visitor<'de> for FlatObject {
            type Value = PythonSettingsObject;
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a flat Python settings JSON object")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut access: M) -> Result<Self::Value, M::Error> {
                let mut values = BTreeMap::new();
                while let Some((key, value)) = access.next_entry::<String, serde_json::Value>()? {
                    if values.insert(key.clone(), value).is_some() {
                        return Err(serde::de::Error::custom(format!(
                            "duplicate Python setting {key}"
                        )));
                    }
                }
                Ok(PythonSettingsObject(values))
            }
        }
        deserializer.deserialize_map(FlatObject)
    }
}

fn python_milliseconds(value: &serde_json::Value) -> Option<u32> {
    let ms = value
        .as_f64()
        .or_else(|| value.as_str()?.trim().parse().ok())?
        * 1000.0;
    let rounded = ms.round();
    (ms >= 0.0
        && rounded <= u32::MAX as f64
        && (ms - rounded).abs() <= 1e-7
        && (ms == 0.0 || rounded > 0.0))
        .then_some(rounded as u32)
}

fn python_u64(
    value: &serde_json::Value,
    key: &str,
    message: &str,
) -> Result<u64, SettingsTransferError> {
    value
        .as_u64()
        .or_else(|| {
            let text = value.as_str()?.trim();
            if text.is_empty() || !text.bytes().all(|digit| digit.is_ascii_digit()) {
                return None;
            }
            text.parse().ok()
        })
        .ok_or_else(|| invalid_python(key, message))
}

fn apply_python_retrieval(
    settings: &mut super::HistoryGenerationSettings,
    key: &str,
    value: &serde_json::Value,
) -> bool {
    use super::{HistoryGenerationSettings as History, HistoryQueryRole, HistoryQueryTail};
    let count = || python_u64(value, key, "expected whole count").ok();
    let mut tail = settings.query_tail.unwrap_or_default();
    match key {
        "MODEL_MESSAGE_LIMIT" => {
            let Some(n) = count()
                .and_then(|n| u8::try_from(n).ok())
                .filter(|n| History::ACTIVE_RANGE.contains(n))
            else {
                return false;
            };
            settings.active_messages = n;
            settings.limit_without_retrieval = true;
            return true;
        }
        "RAG_MAX_RESULTS" => {
            let Some(n) = count()
                .and_then(|n| u8::try_from(n).ok())
                .filter(|n| History::RESULT_RANGE.contains(n))
            else {
                return false;
            };
            settings.max_results = n;
            return true;
        }
        "RAG_CLIP_MAX_CHARS" => {
            let Some(n) = count()
                .and_then(|n| u16::try_from(n).ok())
                .filter(|n| History::CONTENT_RANGE.contains(n))
            else {
                return false;
            };
            settings.max_content_chars = n;
            return true;
        }
        "RAG_QUERY_TAIL_MESSAGES" => {
            let Some(n) = count().filter(|n| *n <= u64::from(HistoryQueryTail::MAX_MESSAGES))
            else {
                return false;
            };
            tail.messages = n as u8;
        }
        "RAG_QUERY_TAIL_MAX_CHARS" => {
            let Some(n) = count()
                .filter(|n| (1..=u64::from(HistoryQueryTail::MAX_CHARS_PER_MESSAGE)).contains(n))
            else {
                return false;
            };
            tail.max_chars_per_message = n as u16;
        }
        "RAG_QUERY_TAIL_ROLE_FILTER" => {
            tail.role = match value
                .as_str()
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase()
                .as_str()
            {
                "user_only" => HistoryQueryRole::Player,
                "assistant_only" => HistoryQueryRole::Assistant,
                "user_and_assistant" => HistoryQueryRole::Conversation,
                _ => return false,
            };
        }
        _ => return false,
    }
    settings.query_tail = Some(tail);
    true
}

fn python_bool(key: &str, value: &serde_json::Value) -> Result<bool, SettingsTransferError> {
    match value {
        serde_json::Value::Bool(value) => Ok(*value),
        serde_json::Value::Number(number) if number.as_u64() == Some(0) => Ok(false),
        serde_json::Value::Number(number) if number.as_u64() == Some(1) => Ok(true),
        serde_json::Value::String(value) => match value.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" | "y" | "t" => Ok(true),
            "0" | "false" | "no" | "off" | "n" | "f" | "" => Ok(false),
            _ => Err(invalid_python(key, "expected a Python boolean")),
        },
        _ => Err(invalid_python(key, "expected a Python boolean")),
    }
}

fn invalid_python(key: &str, message: &str) -> SettingsTransferError {
    SettingsTransferError::InvalidValue(format!("Python {key}: {message}"))
}

impl Migration<&[u8]> for PythonSettingsMigration {
    type Output = StoredSettings;
    type Error = SettingsTransferError;
    fn migrate(&self, _bytes: &[u8]) -> Result<StoredSettings, SettingsTransferError> {
        Err(SettingsTransferError::PythonNeedsTarget)
    }
}

/// Keep the generic startup migration slot, but only validate current settings.
pub(crate) struct SettingsStartupMigration(pub Arc<dyn SettingsRepository>);
impl StartupMigration for SettingsStartupMigration {
    fn name(&self) -> &str {
        "settings"
    }
    fn run(&self) -> Result<(), MigrationError> {
        self.0
            .migrate()
            .map_err(|e| MigrationError::Storage(e.to_string()))
    }
}
