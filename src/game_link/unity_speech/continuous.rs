use super::{CaptureInput, MAX_TRANSCRIPT_BYTES, deliver};
use crate::{
    ai_contract::speech::Transcript,
    ai_runtime::{AiService, runtime_status::RuntimePhase},
    audio::{
        controller::{SpeechSessionPhase, SpeechSessionStamp},
        session::{SpeechConversation, SpeechFuture, SpeechSessionError},
        ticket::SpeechTicket,
    },
    presentation::speech_capture::SharedSpeechCapture,
    settings::{AsrPreferences, SettingsSnapshot},
    voice::AudioArtifact,
};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::{mpsc, watch},
    time::Instant,
};
use tokio_util::sync::CancellationToken;

const RETRY_DELAY: Duration = Duration::from_secs(3);
const SPEECH_TAIL: Duration = Duration::from_millis(500);

fn continuous_enabled(preferences: &AsrPreferences) -> bool {
    preferences.enabled && preferences.input_mode == "continuous"
}

fn idle(phase: SpeechSessionPhase) -> bool {
    matches!(
        phase,
        SpeechSessionPhase::Stopped | SpeechSessionPhase::Failed
    )
}

struct ContinuousConversation {
    session: String,
    input: CaptureInput,
    settings: watch::Receiver<Arc<SettingsSnapshot>>,
    speaking: watch::Receiver<bool>,
    stop: CancellationToken,
    connection: CancellationToken,
    output: mpsc::Sender<Value>,
}

impl SpeechConversation for ContinuousConversation {
    fn reply<'a>(
        &'a self,
        ticket: &'a SpeechTicket,
        transcript: &'a Transcript,
    ) -> SpeechFuture<'a, Option<AudioArtifact>> {
        Box::pin(async move {
            ticket
                .admit(|| {
                    let snapshot = self.settings.borrow();
                    if self.stop.is_cancelled()
                        || self.connection.is_cancelled()
                        || !self.input.matches(&snapshot)
                        || snapshot.values.speech.asr != self.input.preferences
                        || !continuous_enabled(&self.input.preferences)
                        || (self.input.preferences.pause_while_speaking && *self.speaking.borrow())
                    {
                        return Ok(());
                    }
                    let text = transcript.text.trim();
                    if text.is_empty() {
                        return Ok(());
                    }
                    if text.len() > MAX_TRANSCRIPT_BYTES {
                        return Err(SpeechSessionError::Conversation(
                            "game transcript exceeded the capture limit".into(),
                        ));
                    }
                    let delay = self.input.preferences.auto_send_delay();
                    deliver(
                        &self.output,
                        &self.connection,
                        json!({
                            "type": "asr_text",
                            "session_id": self.session,
                            "id": ticket.id().simple().to_string(),
                            "text": text,
                            "final": true,
                            "autosend": delay.is_some(),
                            "delay_sec": delay.unwrap_or_default().as_secs_f64(),
                        }),
                    );
                    Ok(())
                })
                .transpose()?;
            Ok(None)
        })
    }
}

struct RunningCapture {
    stamp: SpeechSessionStamp,
    input: CaptureInput,
    stop: CancellationToken,
}

impl Drop for RunningCapture {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

pub(in crate::game_link) fn supervise_continuous(
    services: SharedSpeechCapture,
    output: mpsc::Sender<Value>,
    connection: CancellationToken,
    session: String,
) -> watch::Sender<bool> {
    let (speaking, activity) = watch::channel(false);
    tokio::spawn(run(services, output, connection, session, activity));
    speaking
}

async fn run(
    services: SharedSpeechCapture,
    output: mpsc::Sender<Value>,
    connection: CancellationToken,
    session: String,
    mut speaking: watch::Receiver<bool>,
) {
    let Ok(mut settings) = services.settings.observe() else {
        return;
    };
    let mut observation = services.controller.lock().await.observe();
    let mut runtime = services.runtime.observe();
    let mut running: Option<RunningCapture> = None;
    let mut was_protected = false;
    let mut resume_at = Instant::now();
    let mut retry_at = Instant::now();
    let mut last_error = None;

    loop {
        if connection.is_cancelled() {
            break;
        }
        let input = {
            let snapshot = settings.borrow_and_update();
            if snapshot.closed {
                break;
            }
            CaptureInput::new(&snapshot.values.speech)
        };
        let preferences = &input.preferences;
        let protected = preferences.pause_while_speaking && *speaking.borrow_and_update();
        let now = Instant::now();
        if was_protected && !protected {
            resume_at = now + SPEECH_TAIL;
        }
        was_protected = protected;

        let stamp = observation.borrow_and_update().stamp();
        let available = continuous_enabled(preferences)
            && services.runtime.snapshot().service(AiService::Asr).phase
                == RuntimePhase::ModelReady;
        let wanted = available && !protected && now >= resume_at;
        if let Some(active) = &running {
            let still_owned = stamp.generation == active.stamp.generation && !idle(stamp.phase);
            if !wanted || !still_owned || active.input != input {
                if still_owned {
                    retry_at = now;
                } else {
                    retry_at = now + RETRY_DELAY;
                }
                running.take();
            }
        }

        let can_start = available && !protected && running.is_none() && idle(stamp.phase);
        let start_at = retry_at.max(resume_at);
        if can_start && now >= start_at {
            let stop = connection.child_token();
            let destination = Arc::new(ContinuousConversation {
                session: session.clone(),
                input: input.clone(),
                settings: settings.clone(),
                speaking: speaking.clone(),
                stop: stop.clone(),
                connection: connection.clone(),
                output: output.clone(),
            });
            match services
                .start_game_capture(&input, destination, None, stop.clone())
                .await
            {
                Ok(stamp) => {
                    last_error = None;
                    running = Some(RunningCapture { stamp, input, stop });
                }
                Err(error) => {
                    stop.cancel();
                    if last_error.as_ref() != Some(&error) {
                        tracing::debug!(%error, "Unity continuous ASR capture unavailable");
                        last_error = Some(error);
                    }
                    retry_at = Instant::now() + RETRY_DELAY;
                }
            }
            continue;
        }

        tokio::select! {
            biased;
            _ = connection.cancelled() => break,
            result = speaking.changed() => if result.is_err() { break; },
            result = settings.changed() => if result.is_err() { break; },
            result = observation.changed() => if result.is_err() { break; },
            _ = runtime.changed() => {},
            _ = tokio::time::sleep_until(start_at), if can_start => {},
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        audio::ticket::SpeechStream,
        settings::{AppSettings, PersistenceState},
    };

    #[tokio::test]
    async fn automatic_utterances_are_unique_final_and_fenced_by_game_speech_and_settings() {
        let preferences = AsrPreferences {
            enabled: true,
            input_mode: "continuous".into(),
            instant_send: true,
            pause_while_speaking: true,
            ..Default::default()
        };
        let mut values = AppSettings::initial_profile();
        values.speech.asr = preferences.clone();
        let snapshot = SettingsSnapshot {
            closed: false,
            revision: 0,
            values,
            persisted_revision: None,
            persistence: PersistenceState::Pending,
        };
        let (settings_tx, settings) = watch::channel(Arc::new(snapshot.clone()));
        let (speaking_tx, speaking) = watch::channel(false);
        let (output, mut received) = mpsc::channel(8);
        let connection = CancellationToken::new();
        let stop = connection.child_token();
        let target = ContinuousConversation {
            session: "unity-session".into(),
            input: CaptureInput::new(&snapshot.values.speech),
            settings,
            speaking,
            stop: stop.clone(),
            connection,
            output,
        };
        let stream = SpeechStream::new(stop.clone());
        let transcript = Transcript {
            text: "hello".into(),
            language: None,
        };
        let first = stream.ticket();
        target.reply(&first, &transcript).await.unwrap();
        target.reply(&first, &transcript).await.unwrap();
        let frame = received.try_recv().unwrap();
        assert_eq!(frame["type"], "asr_text");
        assert_eq!(frame["session_id"], "unity-session");
        assert_eq!(frame["id"], first.id().simple().to_string());
        assert_eq!(frame["text"], "hello");
        assert_eq!(frame["final"], true);
        assert_eq!(frame["autosend"], true);
        assert_eq!(frame["delay_sec"], 3.0);
        assert!(frame.get("capture_id").is_none());
        assert!(received.try_recv().is_err());

        speaking_tx.send_replace(true);
        let muted = stream.ticket();
        target.reply(&muted, &transcript).await.unwrap();
        speaking_tx.send_replace(false);
        target.reply(&muted, &transcript).await.unwrap();
        assert!(received.try_recv().is_err());

        let mut changed = snapshot.clone();
        changed.values.speech.asr.input_mode = "radio".into();
        settings_tx.send_replace(Arc::new(changed));
        target.reply(&stream.ticket(), &transcript).await.unwrap();
        assert!(received.try_recv().is_err());

        let mut switched = snapshot.clone();
        switched.values.speech.asr_model = Some(crate::settings::SpeechModelReference::rust(
            "replacement",
            "b".repeat(64),
        ));
        settings_tx.send_replace(Arc::new(switched));
        target.reply(&stream.ticket(), &transcript).await.unwrap();
        assert!(received.try_recv().is_err());

        settings_tx.send_replace(Arc::new(snapshot));
        stop.cancel();
        target.reply(&stream.ticket(), &transcript).await.unwrap();
        assert!(received.try_recv().is_err());
    }
}
