use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::SettingsError;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TtsBackend {
    #[default]
    Telegram,
    Local,
    Api,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TtsPreferences {
    pub enabled: bool,
    pub backend: TtsBackend,
    pub telegram_auto_connect: bool,
    pub telegram_service: String,
    pub telegram_wait_seconds: u16,
    pub telegram_interval_seconds: u16,
    pub local_language: String,
    pub local_auto_load: bool,
    pub local_lazy_init: bool,
    // Kept for round trips. RemoteVoicePreset owns live API synthesis.
    pub api_profile: String,
    pub api_model: String,
    pub api_speed_percent: u16,
    pub default_voice_id: String,
    pub character_voice_ids: BTreeMap<crate::identity::CharacterId, String>,
}

impl TtsPreferences {
    pub(crate) fn local_voice_for(
        &self,
        actor: Option<crate::identity::CharacterId>,
    ) -> Option<&str> {
        let voice = actor
            .and_then(|id| self.character_voice_ids.get(&id))
            .filter(|voice| !voice.is_empty())
            .unwrap_or(&self.default_voice_id);
        (!voice.is_empty()).then_some(voice.as_str())
    }
}

impl Default for TtsPreferences {
    fn default() -> Self {
        Self {
            enabled: false,
            backend: TtsBackend::Telegram,
            telegram_auto_connect: false,
            telegram_service: "@silero_voice_bot".into(),
            telegram_wait_seconds: 12,
            telegram_interval_seconds: 2,
            local_language: "ru".into(),
            local_auto_load: false,
            local_lazy_init: true,
            api_profile: String::new(),
            api_model: String::new(),
            api_speed_percent: 100,
            default_voice_id: String::new(),
            character_voice_ids: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AsrPreferences {
    #[serde(default)]
    pub recognition_mode: AsrRecognitionMode,
    #[serde(default)]
    pub confirm_streamed_text: bool,
    #[serde(default)]
    pub enabled: bool,
    pub device_id: String,
    pub audio_backend: String,
    pub instant_send: bool,
    pub delayed_send: bool,
    pub merge_chat: bool,
    pub pause_while_speaking: bool,
    pub send_delay_ms: u32,
    pub input_mode: String,
    pub model_languages: BTreeMap<String, String>,
    pub chunk_size: u32,
    pub vad_threshold_milli: u16,
    pub silence_ms: u32,
    pub pre_buffer_ms: u32,
    pub max_speech_ms: u32,
    pub min_speech_ms: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AsrRecognitionMode {
    #[default]
    Batch,
    Streaming,
}

impl AsrPreferences {
    pub(crate) fn language_for(&self, model: &str) -> &str {
        self.model_languages
            .get(model)
            .map(String::as_str)
            .or_else(|| {
                crate::ai_contract::speech_languages::asr_language_capability(model)
                    .map(|capability| capability.default.as_str())
            })
            .unwrap_or("auto")
    }

    pub(crate) fn same_capture_input(&self, current: &SpeechSettings) -> bool {
        let other = &current.asr;
        if self == other {
            return true;
        }
        if let Some(model) = current.selected_model_id(crate::ai_contract::AiService::Asr)
            && self.language_for(model) != other.language_for(model)
        {
            return false;
        }
        let mut input = self.clone();
        input.model_languages.clone_from(&other.model_languages);
        input.instant_send = other.instant_send;
        input.delayed_send = other.delayed_send;
        input.send_delay_ms = other.send_delay_ms;
        &input == other
    }

    /// None keeps a draft. Zero submits immediately. Preserve the saved delay while disabled.
    pub fn auto_send_delay(&self) -> Option<std::time::Duration> {
        self.instant_send.then(|| {
            if self.delayed_send {
                std::time::Duration::from_millis(u64::from(self.send_delay_ms))
            } else {
                std::time::Duration::ZERO
            }
        })
    }
}

impl Default for AsrPreferences {
    fn default() -> Self {
        Self {
            enabled: false,
            recognition_mode: AsrRecognitionMode::Batch,
            confirm_streamed_text: false,
            device_id: String::new(),
            audio_backend: String::new(),
            instant_send: false,
            delayed_send: true,
            merge_chat: true,
            pause_while_speaking: false,
            send_delay_ms: 3000,
            input_mode: "radio".into(),
            model_languages: BTreeMap::new(),
            chunk_size: 512,
            vad_threshold_milli: 500,
            silence_ms: 600,
            pre_buffer_ms: 400,
            max_speech_ms: 30_000,
            min_speech_ms: 350,
        }
    }
}

pub use crate::ai_contract::model_identity::{
    AiModelIdentity as SpeechModelReference, WorkerImplementation,
};

fn validate_speech_model(model: &SpeechModelReference) -> Result<(), SettingsError> {
    model
        .validate_speech_selection()
        .map_err(|error| SettingsError::Validation(error.into()))
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpeechSettings {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    inactive_voices: Vec<LocalVoiceProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_set: Option<crate::ai_contract::VoiceSetReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rvc_model: Option<super::InstalledWorkerReference>,
    #[serde(default)]
    pub tts_conversion: BTreeMap<String, BTreeSet<String>>,
    pub tts: TtsPreferences,
    pub asr: AsrPreferences,
    // Preserve stored plugin data. Native workers use WorkerInferenceSettings and AsrPreferences.
    tts_model_options: BTreeMap<String, serde_json::Value>,
    asr_model_options: BTreeMap<String, serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tts_model: Option<SpeechModelReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asr_model: Option<SpeechModelReference>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LocalVoiceProfile {
    model: SpeechModelReference,
    voice_set: Option<crate::ai_contract::VoiceSetReference>,
    rvc_model: Option<super::InstalledWorkerReference>,
    language: String,
    default_voice_id: String,
    character_voice_ids: BTreeMap<crate::identity::CharacterId, String>,
}

impl SpeechSettings {
    pub(crate) fn same_synthesis_input(
        &self,
        current: &Self,
        actor: Option<crate::identity::CharacterId>,
    ) -> bool {
        let (old, new) = (&self.tts, &current.tts);
        if old.backend != new.backend || old.enabled != new.enabled {
            return false;
        }
        match old.backend {
            TtsBackend::Api => true,
            TtsBackend::Telegram => {
                old.telegram_service == new.telegram_service
                    && old.telegram_wait_seconds == new.telegram_wait_seconds
                    && old.telegram_interval_seconds == new.telegram_interval_seconds
            }
            TtsBackend::Local => {
                self.tts_model == current.tts_model
                    && old.local_language == new.local_language
                    && old.local_voice_for(actor) == new.local_voice_for(actor)
                    && self.voice_set == current.voice_set
                    && self.tts_model.as_ref().is_some_and(|model| {
                        let enabled = self.rvc_enabled_for(model);
                        enabled == current.rvc_enabled_for(model)
                            && (!enabled || self.rvc_model == current.rvc_model)
                    })
            }
        }
    }

    fn current_voice_profile(&self, model: SpeechModelReference) -> LocalVoiceProfile {
        LocalVoiceProfile {
            model,
            voice_set: self.voice_set.clone(),
            rvc_model: self.rvc_model.clone(),
            language: self.tts.local_language.clone(),
            default_voice_id: self.tts.default_voice_id.clone(),
            character_voice_ids: self.tts.character_voice_ids.clone(),
        }
    }

    fn select_tts(&mut self, next: Option<SpeechModelReference>) {
        if self.tts_model == next {
            return;
        }
        // The legacy fields are the only live copy. An unseen model inherits
        // their current values once, including choices made before installation.
        let restored = next.as_ref().and_then(|model| {
            let at = self
                .inactive_voices
                .iter()
                .position(|p| &p.model == model)?;
            Some(self.inactive_voices.remove(at))
        });
        if let Some(previous) = self.tts_model.take() {
            self.inactive_voices
                .push(self.current_voice_profile(previous));
        }
        if let Some(profile) = restored {
            self.voice_set = profile.voice_set;
            self.rvc_model = profile.rvc_model;
            self.tts.local_language = profile.language;
            self.tts.default_voice_id = profile.default_voice_id;
            self.tts.character_voice_ids = profile.character_voice_ids;
        }
        self.tts_model = next;
    }

    pub(crate) fn conversion_for(
        &self,
        target: Option<&SpeechModelReference>,
    ) -> Option<&super::InstalledWorkerReference> {
        self.inactive_voices
            .iter()
            .find(|p| Some(&p.model) == target)
            .map_or(self.rvc_model.as_ref(), |p| p.rvc_model.as_ref())
    }

    pub(super) fn select_conversion_for(
        &mut self,
        target: Option<&SpeechModelReference>,
        selection: super::InstalledWorkerReference,
    ) {
        if let Some(model) = target
            && self.tts_model.as_ref() != Some(model)
        {
            if let Some(profile) = self.inactive_voices.iter_mut().find(|p| &p.model == model) {
                profile.rvc_model = Some(selection);
                return;
            }
            // Before the first TTS selection keep the initial engine available
            // as a default, but remember which worker was configured.
            if self.tts_model.is_none()
                && self.rvc_model.is_none()
                && self.inactive_voices.is_empty()
            {
                self.rvc_model = Some(selection.clone());
            }
            let mut profile = self.current_voice_profile(model.clone());
            profile.rvc_model = Some(selection);
            self.inactive_voices.push(profile);
            return;
        }
        self.rvc_model = Some(selection);
    }

    fn validate_inactive_voices(&self) -> Result<(), SettingsError> {
        let mut seen = std::collections::HashSet::new();
        if self.inactive_voices.len() + usize::from(self.tts_model.is_some()) > 256 {
            return Err(SettingsError::Validation(
                "too many local voice profiles".into(),
            ));
        }
        for profile in &self.inactive_voices {
            validate_speech_model(&profile.model)?;
            if self.tts_model.as_ref() == Some(&profile.model)
                || !seen.insert(&profile.model)
                || profile.voice_set.as_ref().is_some_and(|s| !s.valid())
                || profile.rvc_model.as_ref().is_some_and(|r| !r.validate())
                || !valid_local_voice(
                    &profile.language,
                    &profile.default_voice_id,
                    &profile.character_voice_ids,
                )
            {
                return Err(SettingsError::Validation(
                    "invalid local voice profile".into(),
                ));
            }
        }
        Ok(())
    }
}

fn valid_local_voice(
    language: &str,
    default_voice: &str,
    characters: &BTreeMap<crate::identity::CharacterId, String>,
) -> bool {
    default_voice.len() <= 512
        && characters.len() <= crate::identity::CharacterId::ALL.len()
        && characters.values().all(|voice| voice.len() <= 512)
        && matches!(language, "ru" | "en" | "auto" | "")
}

impl SpeechSettings {
    pub fn rvc_enabled_for(&self, model: &SpeechModelReference) -> bool {
        model
            .worker_id()
            .and_then(|id| self.tts_conversion.get(id))
            .is_some_and(|models| models.contains(&model.model_id))
    }

    pub fn set_rvc_enabled(
        &mut self,
        model: &SpeechModelReference,
        enabled: bool,
    ) -> Result<(), SettingsError> {
        validate_speech_model(model)?;
        let worker = model.worker_id().ok_or_else(|| {
            SettingsError::Validation("RVC requires a publisher TTS worker".into())
        })?;
        if enabled {
            self.tts_conversion
                .entry(worker.into())
                .or_default()
                .insert(model.model_id.clone());
        } else if let Some(models) = self.tts_conversion.get_mut(worker) {
            models.remove(&model.model_id);
            if models.is_empty() {
                self.tts_conversion.remove(worker);
            }
        }
        Ok(())
    }

    pub fn select_model(
        &mut self,
        service: crate::ai_contract::AiService,
        model: Option<SpeechModelReference>,
    ) -> Result<(), SettingsError> {
        if let Some(model) = &model {
            validate_speech_model(model)?;
        }
        match service {
            crate::ai_contract::AiService::Tts => self.select_tts(model),
            crate::ai_contract::AiService::Asr => {
                self.asr.enabled &= model.is_some();
                self.asr_model = model;
            }
            _ => return Err(SettingsError::Validation("not a speech service".into())),
        }
        Ok(())
    }

    pub fn model_ref(
        &self,
        service: crate::ai_contract::AiService,
    ) -> Option<&SpeechModelReference> {
        match service {
            crate::ai_contract::AiService::Tts => self.tts_model.as_ref(),
            crate::ai_contract::AiService::Asr => self.asr_model.as_ref(),
            _ => None,
        }
    }

    /// A model card supplies this identity; implementation is the card's metadata.
    pub fn model_for(
        &self,
        service: crate::ai_contract::AiService,
    ) -> Option<SpeechModelReference> {
        self.model_ref(service).cloned()
    }

    pub fn selected_model_id(&self, service: crate::ai_contract::AiService) -> Option<&str> {
        self.model_ref(service).map(|model| model.model_id.as_str())
    }
}

impl SpeechSettings {
    pub fn validate(&self) -> Result<(), SettingsError> {
        self.validate_inactive_voices()?;
        if self.asr.enabled
            && self.asr_model.as_ref().is_none_or(|model| {
                model.implementation != WorkerImplementation::Rust || model.source.is_none()
            })
        {
            return Err(SettingsError::Validation(
                "Выберите установленную модель распознавания".into(),
            ));
        }
        if self.tts_conversion.len() > 128
            || self.tts_conversion.iter().any(|(worker, models)| {
                !crate::ai_contract::model_identity::valid_worker_id(worker)
                    || models.is_empty()
                    || models.len() > 256
                    || models.iter().any(|model| {
                        validate_speech_model(&SpeechModelReference::rust(model, worker)).is_err()
                    })
            })
        {
            return Err(SettingsError::Validation(
                "invalid TTS conversion preferences".into(),
            ));
        }
        if self.voice_set.as_ref().is_some_and(|set| !set.valid())
            || self
                .rvc_model
                .as_ref()
                .is_some_and(|model| !model.validate())
        {
            return Err(SettingsError::Validation(
                "invalid voice set or voice conversion selection".into(),
            ));
        }
        for service in [
            crate::ai_contract::AiService::Tts,
            crate::ai_contract::AiService::Asr,
        ] {
            if let Some(model) = self.model_ref(service) {
                validate_speech_model(model)?;
            }
        }
        let t = &self.tts;
        if t.telegram_wait_seconds == 0
            || t.telegram_wait_seconds > 600
            || t.telegram_interval_seconds > 600
            || !(50..=200).contains(&t.api_speed_percent)
            || t.telegram_service.len() > 256
            || [t.api_profile.as_str(), t.api_model.as_str()]
                .iter()
                .any(|value| value.len() > 128)
            || !valid_local_voice(
                &t.local_language,
                &t.default_voice_id,
                &t.character_voice_ids,
            )
        {
            return Err(SettingsError::Validation("invalid TTS preferences".into()));
        }
        for models in [&self.tts_model_options, &self.asr_model_options] {
            if models.len() > 64 {
                return Err(SettingsError::Validation(
                    "too many speech model options".into(),
                ));
            }
            for (plugin_id, options) in models {
                if options.get("language").is_some() {
                    return Err(SettingsError::Validation(
                        "language belongs to the typed language preference, not model overrides"
                            .into(),
                    ));
                }
                if plugin_id.is_empty()
                    || plugin_id.len() > 128
                    || !plugin_id.is_ascii()
                    || !plugin_id
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
                    || !options.as_object().is_some_and(|fields| {
                        fields.len() <= 128
                            && fields.iter().all(|(key, value)| {
                                !key.is_empty()
                                    && key.len() <= 128
                                    && match value {
                                        serde_json::Value::String(text) => text.len() <= 4096,
                                        serde_json::Value::Bool(_)
                                        | serde_json::Value::Number(_)
                                        | serde_json::Value::Null => true,
                                        _ => false,
                                    }
                            })
                    })
                    || serde_json::to_vec(options).is_ok_and(|bytes| bytes.len() > 32_768)
                {
                    return Err(SettingsError::Validation(
                        "invalid speech model options".into(),
                    ));
                }
            }
        }
        for (plugin, language) in &self.asr.model_languages {
            if let Some(capability) =
                crate::ai_contract::speech_languages::asr_language_capability(plugin)
                && !capability
                    .choices
                    .iter()
                    .any(|choice| choice.id == *language)
            {
                return Err(SettingsError::Validation(format!(
                    "unsupported ASR language {language} for {plugin}"
                )));
            }
        }
        let a = &self.asr;
        if a.device_id.len() > 512
            || a.audio_backend.len() > 64
            || a.send_delay_ms > 120_000
            || a.chunk_size == 0
            || a.chunk_size > 65_536
            || a.vad_threshold_milli > 1000
            || a.silence_ms > 120_000
            || a.pre_buffer_ms > 30_000
            || !(1000..=600_000).contains(&a.max_speech_ms)
            || a.min_speech_ms > a.max_speech_ms
            || a.model_languages.len() > 64
            || a.model_languages
                .iter()
                .any(|(key, value)| key.len() > 128 || value.len() > 32)
            || !matches!(
                a.input_mode.as_str(),
                "radio" | "continuous" | "push_to_talk"
            )
        {
            return Err(SettingsError::Validation("invalid ASR preferences".into()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn synthesis_checks_only_the_selected_route_and_speaker() {
        use crate::identity::CharacterId::{Crazy, Kind};
        let mut before = SpeechSettings {
            tts_model: Some(SpeechModelReference::rust("first", "a".repeat(64))),
            ..Default::default()
        };
        before.tts.enabled = true;
        before.tts.backend = TtsBackend::Local;
        before.tts.default_voice_id = "fallback".into();
        let mut current = before.clone();
        current.tts.api_speed_percent = 120;
        current.tts.telegram_service = "@other".into();
        current
            .tts
            .character_voice_ids
            .insert(Kind, "another".into());
        assert!(before.same_synthesis_input(&current, Some(Crazy)));
        assert!(!before.same_synthesis_input(&current, Some(Kind)));
        current.tts.default_voice_id.clear();
        assert!(!before.same_synthesis_input(&current, Some(Crazy)));
        current.tts.backend = TtsBackend::Telegram;
        assert!(!before.same_synthesis_input(&current, Some(Crazy)));
        before.tts.backend = TtsBackend::Telegram;
        assert!(!before.same_synthesis_input(&current, Some(Crazy)));
        current
            .tts
            .telegram_service
            .clone_from(&before.tts.telegram_service);
        current.tts_model = None;
        assert!(before.same_synthesis_input(&current, Some(Crazy)));
        current.tts.enabled = false;
        assert!(!before.same_synthesis_input(&current, Some(Crazy)));
    }

    #[test]
    fn asr_language_restores_per_model_and_explicit_default_keeps_capture() {
        use crate::ai_contract::AiService::Asr;
        let whisper = SpeechModelReference::rust("whisper_large_v3", "whisper");
        let giga = SpeechModelReference::rust("gigaam_v3_ctc", "gigaam-v3");
        let mut speech = SpeechSettings::default();
        speech.select_model(Asr, Some(whisper.clone())).unwrap();
        speech
            .asr
            .model_languages
            .insert(whisper.model_id.clone(), "en".into());
        speech.select_model(Asr, Some(giga.clone())).unwrap();
        let before = speech.asr.clone();
        assert_eq!(before.language_for(&giga.model_id), "ru");
        speech
            .asr
            .model_languages
            .insert(giga.model_id.clone(), "ru".into());
        assert!(before.same_capture_input(&speech));
        speech.validate().unwrap();
        let mut loaded: SpeechSettings =
            serde_json::from_slice(&serde_json::to_vec(&speech).unwrap()).unwrap();
        loaded.select_model(Asr, Some(whisper.clone())).unwrap();
        assert_eq!(loaded.asr.language_for(&whisper.model_id), "en");
        loaded.select_model(Asr, Some(giga.clone())).unwrap();
        assert_eq!(loaded.asr.language_for(&giga.model_id), "ru");
    }

    #[test]
    fn plugin_options_round_trip_without_overriding_native_input() {
        let speech = SpeechSettings {
            asr_model: Some(SpeechModelReference::rust("first", "gigaam-v3")),
            ..Default::default()
        };
        let before = speech.asr.clone();
        let mut stored = serde_json::to_value(&speech).unwrap();
        stored["asr_model_options"] = serde_json::json!({"old_asr": {"beam": 4}});
        stored["tts_model_options"] = serde_json::json!({"old_tts": {"speed": 0.9}});
        let mut restored: SpeechSettings = serde_json::from_value(stored.clone()).unwrap();
        restored.validate().unwrap();
        assert_eq!(serde_json::to_value(&restored).unwrap(), stored);
        restored
            .asr
            .model_languages
            .insert("another".into(), "en".into());
        restored
            .asr
            .model_languages
            .insert("first".into(), "auto".into());
        assert!(before.same_capture_input(&restored));
        restored
            .asr
            .model_languages
            .insert("first".into(), "ru".into());
        assert!(!before.same_capture_input(&restored));
    }

    #[tokio::test]
    async fn typed_selection_is_independent_of_preference_edits() {
        use crate::settings::{
            AppSettings, MemorySettingsRepository, SettingsConfig, SettingsLifecycle,
            SettingsSource,
        };
        use crate::{ai_runtime::AiService, presentation::SettingsPresenter};
        use std::sync::Arc;
        let lifecycle = SettingsLifecycle::prepare(SettingsConfig {
            source: SettingsSource::initial(AppSettings::initial_profile()),
            repository: Arc::new(MemorySettingsRepository::new()),
        })
        .await
        .unwrap();
        let owner = lifecycle.owner();
        let presenter = SettingsPresenter::for_test(Arc::clone(&owner));
        let model = SpeechModelReference::rust("shared", "a".repeat(64));
        presenter.asr.model.set(Some(model.clone())).unwrap();
        let before = owner.snapshot_all().unwrap();
        assert_eq!(
            before.values.speech.selected_model_id(AiService::Asr),
            Some("shared")
        );
        assert_eq!(
            before.values.speech.model_for(AiService::Asr),
            Some(model.clone())
        );
        let mut preferences = presenter.asr.preferences.get();
        preferences.send_delay_ms = 3500;
        presenter
            .asr
            .save_preferences(preferences, Some("ru".into()), None)
            .unwrap();
        let after = owner.snapshot_all().unwrap();
        assert_eq!(after.revision, before.revision + 1);
        assert_eq!(
            after
                .values
                .speech
                .asr
                .model_languages
                .get("shared")
                .map(String::as_str),
            Some("ru")
        );
        assert_eq!(after.values.speech.asr.send_delay_ms, 3500);
        let mut encoded = serde_json::to_value(&after.values.speech.asr).unwrap();
        assert!(encoded.get("recognizer_id").is_none());
        encoded["recognizer_id"] = serde_json::json!("different");
        assert!(serde_json::from_value::<AsrPreferences>(encoded).is_err());
        assert_eq!(presenter.asr.model.get(), Some(model));
        presenter.asr.model.set(None).unwrap();
        assert_eq!(
            owner
                .snapshot_all()
                .unwrap()
                .values
                .speech
                .selected_model_id(AiService::Asr),
            None
        );
        assert_eq!(presenter.asr.model.get(), None);
        assert_eq!(presenter.tts.model.get(), None);
    }
    #[test]
    fn local_profiles_restore_exact_source_and_explicit_empty_after_restart() {
        use crate::ai_contract::{AiService::Tts, VoiceSetReference};
        use crate::settings::InstalledWorkerReference;
        let a = SpeechModelReference::rust("voice", "silero-tts");
        let b = SpeechModelReference::rust("voice", "f5-tts");
        let mut saved = SpeechSettings::default();
        saved.select_model(Tts, Some(a.clone())).unwrap();
        let voices = VoiceSetReference {
            id: "primary".into(),
            revision: "a".repeat(64),
        };
        let rvc = InstalledWorkerReference {
            package_id: "rvc-v2".into(),
            model_id: "rvc_v2".into(),
        };
        saved.voice_set = Some(voices.clone());
        let kind = crate::identity::CharacterId::Kind;
        saved.tts.default_voice_id = "primary".into();
        saved
            .tts
            .character_voice_ids
            .insert(kind, "secondary".into());
        saved.rvc_model = Some(rvc.clone());
        saved.set_rvc_enabled(&a, true).unwrap();
        let legacy = serde_json::to_value(&saved).unwrap();
        assert!(legacy.get("inactive_voices").is_none());
        let mut saved: SpeechSettings = serde_json::from_value(legacy).unwrap();
        saved.select_model(Tts, Some(b.clone())).unwrap();
        assert_eq!(saved.voice_set.as_ref(), Some(&voices));
        saved.voice_set = None;
        saved.rvc_model = None;
        saved.tts.local_language = "en".into();
        saved.tts.default_voice_id.clear();
        saved.tts.character_voice_ids.clear();
        saved.select_model(Tts, None).unwrap();
        saved.validate().unwrap();
        let mut loaded: SpeechSettings =
            serde_json::from_slice(&serde_json::to_vec(&saved).unwrap()).unwrap();
        loaded.select_model(Tts, Some(a.clone())).unwrap();
        assert_eq!(loaded.voice_set, Some(voices));
        assert_eq!(loaded.rvc_model, Some(rvc));
        assert_eq!(loaded.tts.local_language, "ru");
        assert_eq!(loaded.tts.default_voice_id, "primary");
        assert_eq!(loaded.tts.character_voice_ids[&kind], "secondary");
        assert!(loaded.rvc_enabled_for(&a));
        assert_eq!(loaded.conversion_for(Some(&b)), None);
        loaded.select_model(Tts, Some(b.clone())).unwrap();
        assert_eq!(loaded.voice_set, None);
        assert_eq!(loaded.rvc_model, None);
        assert!(!loaded.rvc_enabled_for(&b));
        assert_eq!(loaded.tts.local_language, "en");
        assert!(
            loaded.tts.default_voice_id.is_empty() && loaded.tts.character_voice_ids.is_empty()
        );
        loaded.validate().unwrap();
        let mut invalid = loaded.clone();
        invalid
            .inactive_voices
            .push(invalid.inactive_voices[0].clone());
        assert!(invalid.validate().is_err());
        loaded.inactive_voices[0].model = b;
        assert!(loaded.validate().is_err());
    }
    #[test]
    fn configuring_two_workers_before_selection_preserves_both_engines() {
        let mut speech = SpeechSettings::default();
        let a = SpeechModelReference::rust("voice", "f5-tts");
        let b = SpeechModelReference::rust("voice", "silero-tts");
        let engine = |id: &str| crate::settings::InstalledWorkerReference {
            package_id: "rvc-v2".into(),
            model_id: id.into(),
        };
        speech.select_conversion_for(Some(&a), engine("first"));
        speech.select_conversion_for(Some(&b), engine("second"));
        speech
            .select_model(crate::ai_contract::AiService::Tts, Some(b))
            .unwrap();
        assert_eq!(speech.rvc_model, Some(engine("second")));
        speech
            .select_model(crate::ai_contract::AiService::Tts, Some(a))
            .unwrap();
        assert_eq!(speech.rvc_model, Some(engine("first")));
        speech.validate().unwrap();
    }

    #[test]
    fn rvc_preferences_are_scoped_to_worker_and_model() {
        let first = SpeechModelReference::rust("voice", "silero-tts");
        let second = SpeechModelReference::rust("voice", "f5-tts");
        let mut settings = SpeechSettings::default();
        settings.set_rvc_enabled(&first, true).unwrap();
        assert!(settings.rvc_enabled_for(&first));
        assert!(!settings.rvc_enabled_for(&second));
        assert!(
            settings
                .set_rvc_enabled(&SpeechModelReference::python("voice"), true)
                .is_err()
        );
        let encoded = serde_json::to_value(&settings).unwrap();
        let decoded: SpeechSettings = serde_json::from_value(encoded.clone()).unwrap();
        assert!(decoded.rvc_enabled_for(&first));
        let mut legacy = encoded;
        legacy["tts_rvc_revisions"] = serde_json::json!(["a".repeat(64)]);
        assert!(serde_json::from_value::<SpeechSettings>(legacy).is_err());
        settings.set_rvc_enabled(&second, true).unwrap();
        settings.set_rvc_enabled(&first, false).unwrap();
        assert!(settings.rvc_enabled_for(&second));
        assert!(!settings.rvc_enabled_for(&first));
    }

    #[test]
    fn same_named_implementations_are_distinct_models() {
        let mut saved = SpeechSettings::default();
        assert_eq!(saved.model_for(crate::ai_contract::AiService::Tts), None);
        let python = SpeechModelReference::python("voice");
        let rust = SpeechModelReference::rust("voice", "a".repeat(64));
        assert_ne!(python, rust);
        saved.tts_model = Some(rust.clone());
        saved.asr_model = Some(SpeechModelReference::python("recognizer"));
        let encoded = serde_json::to_value(&saved).unwrap();
        assert!(encoded.get("tts_engine").is_none());
        assert_eq!(
            serde_json::from_value::<SpeechSettings>(encoded)
                .unwrap()
                .model_for(crate::ai_contract::AiService::Tts),
            Some(rust)
        );
        let mut legacy = serde_json::to_value(SpeechSettings::default()).unwrap();
        legacy["tts_engine"] = serde_json::json!({"engine":"native","model_id":"voice","manifest_sha256":"a".repeat(64)});
        assert!(serde_json::from_value::<SpeechSettings>(legacy).is_err());
    }
}
