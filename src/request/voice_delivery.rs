use crate::{identity::CharacterId, settings::SettingsSnapshot, voice::VoiceOptions};

#[derive(Clone, Copy)]
pub(crate) enum VoiceDestination {
    Launcher,
    Game,
}

impl VoiceDestination {
    pub(crate) fn enabled(self, settings: &SettingsSnapshot, actor: CharacterId) -> bool {
        !settings.closed
            && actor.runtime_profile().voice_enabled
            && settings.values.speech.tts.enabled
            && match self {
                Self::Launcher => settings.values.voice.in_launcher,
                Self::Game => settings.values.voice.in_game,
            }
    }

    pub(crate) fn options(
        self,
        settings: &SettingsSnapshot,
        actor: CharacterId,
    ) -> Option<VoiceOptions> {
        self.enabled(settings, actor).then(|| VoiceOptions {
            character: Some(actor),
            voice: settings.values.voice.voice.clone(),
            volume: settings.values.voice.volume,
        })
    }

    pub(crate) fn current(
        self,
        actor: CharacterId,
        saved: &SettingsSnapshot,
        now: &SettingsSnapshot,
    ) -> bool {
        self.enabled(now, actor)
            && now.values.voice.voice == saved.values.voice.voice
            && now.values.voice.volume == saved.values.voice.volume
            && (saved.revision == now.revision
                || (saved
                    .values
                    .speech
                    .same_synthesis_input(&now.values.speech, Some(actor))
                    && (saved.values.speech.tts.backend != crate::settings::TtsBackend::Local
                        || crate::settings::speech_input::same_local_tts_input(
                            &saved.values,
                            &now.values,
                            actor,
                        ))))
    }
}

#[test]
fn queued_speech_rejects_changed_speaker_pitch_and_inference_for_its_actor_only() {
    use crate::settings::{
        AppSettings, InferenceParameter, PersistenceState, SileroVoice, SpeechModelReference,
        TtsBackend, WorkerInferenceEdit,
    };
    let mut saved = SettingsSnapshot {
        closed: false,
        revision: 1,
        values: AppSettings::initial_profile(),
        persisted_revision: Some(1),
        persistence: PersistenceState::Saved(1),
    };
    let model = SpeechModelReference::rust("v5_ru", "silero-tts");
    saved.values.voice.in_launcher = true;
    saved.values.speech.tts.enabled = true;
    saved.values.speech.tts.backend = TtsBackend::Local;
    saved.values.speech.tts_model = Some(model.clone());
    saved.values.speech.set_rvc_enabled(&model, true).unwrap();
    let edit = |s: &mut SettingsSnapshot, id, speaker: &str, pitch| {
        s.values
            .worker_inference
            .edit(
                "silero-tts",
                "v5_ru",
                WorkerInferenceEdit::SileroVoice(
                    id,
                    SileroVoice {
                        speaker: speaker.into(),
                        pitch,
                    },
                ),
            )
            .unwrap();
    };
    let actor = CharacterId::Kind;
    edit(&mut saved, actor, "aidar", 2);
    let mut now = saved.clone();
    now.revision += 1;
    let route = VoiceDestination::Launcher;
    edit(&mut now, CharacterId::Crazy, "xenia", 5);
    assert!(route.current(actor, &saved, &now));
    edit(&mut now, actor, "aidar", 3);
    assert!(!route.current(actor, &saved, &now));
    edit(&mut now, actor, "baya", 2);
    assert!(!route.current(actor, &saved, &now));
    saved.values.speech.tts_model = Some(SpeechModelReference::rust("f5_tts_ru", "f5-tts"));
    now = saved.clone();
    now.revision += 1;
    now.values
        .worker_inference
        .edit(
            "f5-tts",
            "f5_tts_ru",
            WorkerInferenceEdit::Parameter(InferenceParameter::Steps, 12),
        )
        .unwrap();
    assert!(!route.current(actor, &saved, &now));
}
