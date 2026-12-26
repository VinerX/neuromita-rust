use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use crate::{
    ai_runtime::AiService,
    audio::controller::{CaptureInput, SpeechSessionStamp},
    identity::CharacterId,
};

#[derive(Default)]
pub(crate) struct CaptureTools {
    pub ffmpeg: std::path::PathBuf,
    pub ffplay: std::path::PathBuf,
}

enum CaptureTrigger<'a> {
    Configured,
    VoiceActivity,
    GameHold(&'a CaptureInput),
    GameVoiceActivity(&'a CaptureInput),
}

/// Shared application speech capture administration for GUI, MCP and Unity clients.
/// Neither interface owns a separate ASR worker, controller, or transcript queue.
#[derive(Clone)]
pub(crate) struct SharedSpeechCapture {
    pub(crate) settings: Arc<crate::settings::SettingsOwner>,
    pub(crate) runtime: super::RuntimeStatePresenter,
    pub(crate) recognizer: Option<Arc<dyn crate::audio::session::SpeechTranscriber>>,
    pub(crate) audio_input: Arc<crate::audio::input_owner::AudioInputOwner>,
    pub(crate) controller:
        Arc<tokio::sync::Mutex<crate::audio::controller::SpeechSessionController>>,
    pub(crate) transcripts: Arc<crate::audio::transcript_bridge::SpeechTranscriptHub>,
    pub(crate) stop: CancellationToken,
}

impl SharedSpeechCapture {
    pub(crate) fn transcripts(&self) -> Arc<crate::audio::transcript_bridge::SpeechTranscriptHub> {
        Arc::clone(&self.transcripts)
    }

    pub(crate) async fn start(
        &self,
        character: CharacterId,
        selection_revision: u64,
        tools: CaptureTools,
        voice_activity: bool,
        expected: Option<SpeechSessionStamp>,
        hold: Option<uuid::Uuid>,
    ) -> Result<(), String> {
        self.start_destination(
            self.transcripts.destination(character, selection_revision),
            tools,
            if voice_activity {
                CaptureTrigger::VoiceActivity
            } else {
                CaptureTrigger::Configured
            },
            expected,
            hold,
            self.stop.child_token(),
        )
        .await
        .map(|_| ())
    }

    pub(crate) async fn start_game_capture(
        &self,
        input: &CaptureInput,
        destination: Arc<dyn crate::audio::session::SpeechConversation>,
        hold: Option<uuid::Uuid>,
        stop: CancellationToken,
    ) -> Result<SpeechSessionStamp, String> {
        use crate::audio::controller::SpeechSessionPhase;
        let expected = self.controller.lock().await.observation().stamp();
        if !matches!(
            expected.phase,
            SpeechSessionPhase::Stopped | SpeechSessionPhase::Failed
        ) {
            return Err("another speech capture is running".into());
        }
        self.start_destination(
            destination,
            CaptureTools::default(),
            if hold.is_some() {
                CaptureTrigger::GameHold(input)
            } else {
                CaptureTrigger::GameVoiceActivity(input)
            },
            Some(expected),
            hold,
            stop,
        )
        .await
    }

    async fn start_destination(
        &self,
        destination: Arc<dyn crate::audio::session::SpeechConversation>,
        tools: CaptureTools,
        trigger: CaptureTrigger<'_>,
        expected: Option<SpeechSessionStamp>,
        hold: Option<uuid::Uuid>,
        stop: CancellationToken,
    ) -> Result<SpeechSessionStamp, String> {
        if self.stop.is_cancelled() || stop.is_cancelled() {
            return Err("application or capture is stopping".into());
        }
        let settings = self
            .settings
            .snapshot_all()
            .map_err(|error| error.to_string())?;
        let input = match trigger {
            CaptureTrigger::GameHold(input) | CaptureTrigger::GameVoiceActivity(input) => {
                if !input.matches(&settings) {
                    return Err("ASR selection changed before capture".into());
                }
                input.clone()
            }
            _ => CaptureInput::new(&settings.values.speech),
        };
        let preferences = &input.preferences;
        if !preferences.enabled {
            return Err("Включите распознавание речи в настройках".into());
        }
        let runtime = self.runtime.refresh_status().await;
        if runtime.service(AiService::Asr).phase
            != crate::ai_runtime::runtime_status::RuntimePhase::ModelReady
        {
            return Err("ASR model must be initialized before capture".into());
        }
        let recognizer = self
            .recognizer
            .as_ref()
            .ok_or("ASR worker has not been activated")?;
        let CaptureTools { ffmpeg, ffplay } = tools;
        let ffmpeg = if ffmpeg.as_os_str().is_empty() {
            self.audio_input.ffmpeg().unwrap_or_default()
        } else {
            ffmpeg
        };
        let ffplay = if ffplay.as_os_str().is_empty() {
            self.audio_input.ffplay().unwrap_or_default()
        } else {
            ffplay
        };
        let devices = self
            .audio_input
            .devices(Some(&ffmpeg))
            .await
            .map_err(|error| error.to_string())?;
        if !devices.iter().any(|device| {
            device.id == preferences.device_id && device.backend == preferences.audio_backend
        }) {
            return Err("selected recording device is unavailable for configured backend".into());
        }
        let config = crate::audio::controller::SpeechCaptureConfig::from_preferences(
            preferences,
            ffmpeg,
            ffplay,
        )
        .and_then(|config| config.bind_input(input))
        .map_err(|error| error.to_string())?;
        use crate::audio::controller::CaptureMode;
        let config = match trigger {
            CaptureTrigger::GameHold(_) => {
                if !matches!(config.mode(), CaptureMode::Radio | CaptureMode::PushToTalk) {
                    return Err("manual game capture requires push-to-talk or radio mode".into());
                }
                config.with_one_shot_hold()
            }
            CaptureTrigger::GameVoiceActivity(_) => {
                if config.mode() != CaptureMode::Continuous {
                    return Err("continuous game capture requires VAD mode".into());
                }
                config.with_game_voice_activity()
            }
            CaptureTrigger::VoiceActivity => config.with_voice_activity(),
            CaptureTrigger::Configured => config,
        };
        let handler = crate::audio::session::SpeechInputHandler::new(
            Arc::clone(recognizer),
            destination,
            crate::audio::controller::playback(&config),
        );
        self.audio_input
            .start_capture_at(handler, stop, config, expected, hold)
            .await
            .map_err(|error| error.to_string())
    }

    pub(crate) async fn stop(&self) {
        self.audio_input.stop_capture().await;
    }

    pub(crate) async fn stop_at(&self, expected: SpeechSessionStamp) -> Result<(), String> {
        self.audio_input
            .stop_capture_at(Some(expected))
            .await
            .map_err(|error| error.to_string())
    }

    pub(crate) async fn begin_hold(
        &self,
        expected: SpeechSessionStamp,
        hold: uuid::Uuid,
    ) -> Result<(), String> {
        if self.stop.is_cancelled() {
            return Err("application is stopping".into());
        }
        self.controller
            .lock()
            .await
            .begin_hold(expected, hold)
            .await
            .map_err(|error| error.to_string())
    }

    pub(crate) async fn finish_game_hold(&self, hold: uuid::Uuid) -> Result<(), String> {
        self.controller
            .lock()
            .await
            .finish_hold(hold)
            .await
            .map_err(|error| error.to_string())
    }

    pub(crate) async fn end_hold(&self, hold: uuid::Uuid) {
        self.controller.lock().await.end_hold(hold).await;
    }

    pub(crate) async fn press(&self, pressed: bool) -> Result<(), String> {
        if self.stop.is_cancelled() {
            return Err("application is stopping".into());
        }
        self.controller
            .lock()
            .await
            .press(pressed)
            .await
            .map_err(|error| error.to_string())
    }
}
