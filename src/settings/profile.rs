use super::*;
use crate::ai_contract::{NativeBackend, valid_set_id};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

macro_rules! preferences {
    ($($(#[$attr:meta])* $name:ident: $ty:ty => $($field:ident).+),+ $(,)?) => {
        #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(deny_unknown_fields)]
        pub(super) struct UserPreferences {
            $($(#[$attr])* $name: $ty,)+
        }
        impl UserPreferences {
            pub(super) fn read(source: &AppSettings) -> Self {
                Self { $($name: source.$($field).+.clone(),)+ }
            }
            pub(super) fn apply(self, target: &mut AppSettings) {
                $(target.$($field).+ = self.$name;)+
            }
        }
    };
}

preferences! {
    interface: InterfaceSettings => interface,
    voice: VoiceSettings => voice,
    reminders: RemindersSettings => reminders,
    onboarding: OnboardingSettings => onboarding,
    minigames: MinigameSettings => minigames,
    #[serde(default)]
    dialogue: DialogueSettings => dialogue,
    memory: MemorySettings => memory,
    history_generation: HistoryGenerationSettings => history_generation,
    #[serde(default)]
    retrieval_profiles: RetrievalProfiles => retrieval_profiles,
    document_results: u8 => document_generation.max_results,
    document_chars: u16 => document_generation.max_content_chars,
    capture_interval: u32 => capture.interval_ms,
    capture_quality: u8 => capture.jpeg_quality,
    screen_size: CaptureSize => capture.screen_size,
    camera_interval: u32 => capture.camera.interval_ms,
    camera_quality: u8 => capture.camera.jpeg_quality,
    camera_size: CaptureSize => capture.camera.size,
    game_frames: u8 => capture.game_camera.frames_to_send,
    recognition_mode: AsrRecognitionMode => speech.asr.recognition_mode,
    confirm_streamed_text: bool => speech.asr.confirm_streamed_text,
    instant_send: bool => speech.asr.instant_send,
    delayed_send: bool => speech.asr.delayed_send,
    merge_chat: bool => speech.asr.merge_chat,
    pause_while_speaking: bool => speech.asr.pause_while_speaking,
    send_delay_ms: u32 => speech.asr.send_delay_ms,
    input_mode: String => speech.asr.input_mode,
    model_languages: BTreeMap<String,String> => speech.asr.model_languages,
    chunk_size: u32 => speech.asr.chunk_size,
    vad_threshold_milli: u16 => speech.asr.vad_threshold_milli,
    silence_ms: u32 => speech.asr.silence_ms,
    pre_buffer_ms: u32 => speech.asr.pre_buffer_ms,
    max_speech_ms: u32 => speech.asr.max_speech_ms,
    min_speech_ms: u32 => speech.asr.min_speech_ms,
    local_language: String => speech.tts.local_language,
    local_lazy_init: bool => speech.tts.local_lazy_init,
    api_speed_percent: u16 => speech.tts.api_speed_percent,
    default_voice_id: String => speech.tts.default_voice_id,
    character_voice_ids: BTreeMap<crate::identity::CharacterId,String> => speech.tts.character_voice_ids,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelRequirement {
    pub worker: String,
    pub model: String,
    pub backend: Option<NativeBackend>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileRequirements {
    pub models: Vec<ModelRequirement>,
    pub voice_set: Option<String>,
}

impl ProfileRequirements {
    pub fn from_settings(settings: &AppSettings) -> Self {
        let speech = &settings.speech;
        let mut models = Vec::new();
        let mut add = |worker: &str, model: &str| {
            let item = ModelRequirement {
                worker: worker.into(),
                model: model.into(),
                backend: settings
                    .native_workers
                    .for_package(worker)
                    .and_then(|entries| entries.get(model))
                    .map(|choice| choice.backend),
            };
            if !models.contains(&item) {
                models.push(item);
            }
        };
        for selected in [&speech.tts_model, &speech.asr_model].into_iter().flatten() {
            if let Some(worker) = selected.worker_id() {
                add(worker, &selected.model_id);
            }
        }
        if let Some(rvc) = &speech.rvc_model {
            add(&rvc.package_id, &rvc.model_id);
        }
        if let Some(rag) = &settings.native_knowledge.0 {
            add(&rag.embedding.package_id, &rag.embedding.model_id);
            if let Some(reranker) = &rag.reranker {
                add(&reranker.model.package_id, &reranker.model.model_id);
            }
        }
        Self {
            models,
            voice_set: speech.voice_set.as_ref().map(|set| set.id.clone()),
        }
    }

    pub(super) fn validate(&self) -> Result<(), SettingsTransferError> {
        if self.models.len() > 5
            || self.voice_set.as_ref().is_some_and(|id| !valid_set_id(id))
            || self.models.iter().enumerate().any(|(i, m)| {
                let reference = InstalledWorkerReference {
                    model_id: m.model.clone(),
                    package_id: m.worker.clone(),
                };
                !reference.validate()
                    || m.model.split('/').any(|s| matches!(s, "" | "." | ".."))
                    || self.models[..i]
                        .iter()
                        .any(|old| old.worker == m.worker && old.model == m.model)
            })
        {
            return Err(SettingsTransferError::InvalidEnvelope(
                "invalid component requirements".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Profile {
    pub revision: u64,
    pub preferences: UserPreferences,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requirements: Option<ProfileRequirements>,
}

#[test]
fn optional_requirements_carry_identity_only() {
    let mut settings = AppSettings::initial_profile();
    settings.speech.tts_model = Some(SpeechModelReference::rust("f5_tts_ru", "f5-tts"));
    settings.speech.asr.device_id = "private-mic".into();
    let stored = StoredSettings {
        revision: 1,
        settings,
    };
    let bytes = SettingsTransfer::with_requirements(stored)
        .unwrap()
        .encode()
        .unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("private-mic"));
    let decoded = SettingsTransfer::decode(&bytes).unwrap();
    let model = &decoded.requirements().unwrap().models[0];
    assert_eq!(model.worker, "f5-tts");
    assert_eq!(model.model, "f5_tts_ru");
    assert!(decoded.stored().settings.speech.tts_model.is_none());
    let mut bad: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    bad["requirements"]["models"][0]["model"] = "../path".into();
    assert!(SettingsTransfer::decode(&serde_json::to_vec(&bad).unwrap()).is_err());
}
