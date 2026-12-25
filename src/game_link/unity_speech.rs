//! Unity speech capture over the application-owned ASR controller.
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::{
    ai_contract::speech::Transcript,
    audio::{
        controller::{SpeechSessionObservation, SpeechSessionPhase, SpeechSessionStamp},
        session::{SpeechConversation, SpeechFuture, SpeechSessionError},
        ticket::SpeechTicket,
    },
    presentation::speech_capture::SharedSpeechCapture,
    settings::{AsrPreferences, SettingsOwner},
    voice::AudioArtifact,
};

mod continuous;
pub(super) use continuous::supervise_continuous;

const HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_TRANSCRIPT_BYTES: usize = 65_536;

pub(super) fn manual_enabled(preferences: &AsrPreferences) -> bool {
    preferences.enabled && matches!(preferences.input_mode.as_str(), "radio" | "push_to_talk")
}

#[derive(Default)]
pub(super) struct ManualCapture {
    generation: u64,
    active: Option<Capture>,
}

struct Capture {
    key: CaptureKey,
    activity: watch::Sender<Option<Instant>>,
    stop: CancellationToken,
    task: JoinHandle<()>,
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

#[derive(Clone)]
struct CaptureKey {
    session: String,
    press: u64,
    id: Uuid,
}

impl CaptureKey {
    fn status(
        &self,
        phase: &str,
        active: bool,
        revision: u64,
        pending: u64,
        error: Option<&str>,
    ) -> Value {
        json!({
            "type": "asr_capture_state", "session_id": self.session,
            "press_generation": self.press, "capture_id": self.id.simple().to_string(),
            "phase": phase, "active": active, "revision": revision, "pending": pending,
            "error": error,
        })
    }

    fn text(&self, text: String, preferences: &AsrPreferences) -> Value {
        let delay = preferences.auto_send_delay();
        json!({
            "type": "asr_text", "session_id": self.session,
            "press_generation": self.press, "capture_id": self.id.simple().to_string(),
            "id": self.id.simple().to_string(), "revision": 1, "final": true,
            "text": text, "autosend": delay.is_some(),
            "delay_sec": delay.unwrap_or_default().as_secs_f64(),
        })
    }
}

#[derive(Default)]
struct TranscriptBuffer(Mutex<String>);

impl SpeechConversation for TranscriptBuffer {
    fn reply<'a>(
        &'a self,
        ticket: &'a SpeechTicket,
        transcript: &'a Transcript,
    ) -> SpeechFuture<'a, Option<AudioArtifact>> {
        Box::pin(async move {
            ticket
                .admit(|| {
                    let mut text = self.0.lock().map_err(|_| {
                        SpeechSessionError::Conversation("game transcript lock poisoned".into())
                    })?;
                    let part = transcript.text.trim();
                    if part.is_empty() {
                        return Ok(());
                    }
                    if text.len() + part.len() + 1 > MAX_TRANSCRIPT_BYTES {
                        return Err(SpeechSessionError::Conversation(
                            "game transcript exceeded the capture limit".into(),
                        ));
                    }
                    if !text.is_empty() {
                        text.push(' ');
                    }
                    text.push_str(part);
                    Ok(())
                })
                .transpose()?;
            Ok(None)
        })
    }
}

fn ack(session: &str, generation: u64, active: bool, error: Option<&str>) -> Value {
    json!({
        "type": "asr_capture_state", "phase": "ack", "session_id": session,
        "command_generation": generation, "active": active, "error": error,
    })
}

fn deliver(output: &mpsc::Sender<Value>, connection: &CancellationToken, frame: Value) {
    if !connection.is_cancelled() && output.try_send(frame).is_err() {
        connection.cancel();
    }
}

impl ManualCapture {
    pub(super) fn cancel_active(&mut self) {
        self.active.take();
    }

    pub(super) async fn command(
        &mut self,
        services: &SharedSpeechCapture,
        output: &mpsc::Sender<Value>,
        connection: &CancellationToken,
        session: String,
        generation: u64,
        pressed: bool,
        cancelled: bool,
    ) {
        if generation <= self.generation {
            return;
        }
        self.generation = generation;
        if self
            .active
            .as_ref()
            .is_some_and(|capture| capture.task.is_finished())
        {
            let interrupted = self
                .active
                .as_ref()
                .is_some_and(|capture| capture.activity.borrow().is_some());
            self.active.take();
            if pressed && !cancelled && interrupted {
                deliver(
                    output,
                    connection,
                    ack(&session, generation, false, Some("capture_cancelled")),
                );
                return;
            }
        }
        if cancelled {
            self.active.take();
            deliver(
                output,
                connection,
                json!({
                    "type": "asr_capture_state", "session_id": session,
                    "phase": "session_cancelled", "through_generation": generation,
                    "error": "capture_cancelled",
                }),
            );
            return;
        }
        if !pressed {
            deliver(output, connection, ack(&session, generation, false, None));
            if let Some(capture) = self
                .active
                .as_ref()
                .filter(|capture| capture.activity.borrow().is_some())
            {
                deliver(
                    output,
                    connection,
                    capture.key.status("recognizing", false, 2, 1, None),
                );
                capture.activity.send_replace(None);
                if let Err(reason) = services.finish_game_hold(capture.key.id).await {
                    tracing::debug!(%reason, "Unity ASR capture release failed");
                    capture.stop.cancel();
                    deliver(
                        output,
                        connection,
                        capture
                            .key
                            .status("cancelled", false, 3, 0, Some("capture_cancelled")),
                    );
                }
            }
            return;
        }
        if let Some(capture) = &self.active {
            if capture.activity.borrow().is_some() && !capture.stop.is_cancelled() {
                capture
                    .activity
                    .send_replace(Some(Instant::now() + HEARTBEAT_TIMEOUT));
                deliver(output, connection, ack(&session, generation, true, None));
            } else {
                deliver(
                    output,
                    connection,
                    ack(&session, generation, false, Some("capture_busy")),
                );
            }
            return;
        }

        let preferences = match services.settings.snapshot_all() {
            Ok(snapshot) if manual_enabled(&snapshot.values.speech.asr) => {
                snapshot.values.speech.asr.clone()
            }
            _ => {
                deliver(
                    output,
                    connection,
                    ack(&session, generation, false, Some("microphone_disabled")),
                );
                return;
            }
        };
        let key = CaptureKey {
            session,
            press: generation,
            id: Uuid::new_v4(),
        };
        let stop = connection.child_token();
        let buffer = Arc::new(TranscriptBuffer::default());
        let observer = services.controller.lock().await.observe();
        if !matches!(
            observer.borrow().snapshot.phase,
            SpeechSessionPhase::Stopped | SpeechSessionPhase::Failed
        ) {
            deliver(
                output,
                connection,
                ack(&key.session, generation, false, Some("capture_busy")),
            );
            return;
        }
        let stamp = match services
            .start_game_capture(buffer.clone(), Some(key.id), stop.clone())
            .await
        {
            Ok(stamp) => stamp,
            Err(reason) => {
                stop.cancel();
                tracing::debug!(%reason, "Unity ASR capture start failed");
                deliver(
                    output,
                    connection,
                    ack(&key.session, generation, false, Some("capture_not_ready")),
                );
                return;
            }
        };
        let (activity, updates) = watch::channel(Some(Instant::now() + HEARTBEAT_TIMEOUT));
        deliver(
            output,
            connection,
            ack(&key.session, generation, true, None),
        );
        deliver(
            output,
            connection,
            key.status("listening", true, 1, 0, None),
        );
        let task = tokio::spawn(observe_capture(
            key.clone(),
            buffer,
            preferences,
            observer,
            stamp,
            updates,
            stop.clone(),
            output.clone(),
            connection.clone(),
            services.settings.clone(),
        ));
        self.active = Some(Capture {
            key,
            activity,
            stop,
            task,
        });
    }
}

async fn observe_capture(
    key: CaptureKey,
    buffer: Arc<TranscriptBuffer>,
    preferences: AsrPreferences,
    mut observer: watch::Receiver<SpeechSessionObservation>,
    stamp: SpeechSessionStamp,
    mut activity: watch::Receiver<Option<Instant>>,
    stop: CancellationToken,
    output: mpsc::Sender<Value>,
    connection: CancellationToken,
    settings: Arc<SettingsOwner>,
) {
    let _stop_capture = stop.clone().drop_guard();
    let Ok(mut settings_updates) = settings.observe() else {
        deliver(
            &output,
            &connection,
            key.status("cancelled", false, 3, 0, Some("capture_cancelled")),
        );
        return;
    };
    let error = loop {
        if stop.is_cancelled() {
            return;
        }
        let deadline = *activity.borrow_and_update();
        let current = observer.borrow_and_update().clone();
        if current.generation != stamp.generation {
            break Some("capture_cancelled");
        }
        match current.snapshot.phase {
            SpeechSessionPhase::Failed => break Some("recognition_failed"),
            SpeechSessionPhase::Stopped if deadline.is_none() => break None,
            SpeechSessionPhase::Stopped => break Some("capture_cancelled"),
            _ => {}
        }
        {
            let settings = settings_updates.borrow_and_update();
            let current = &settings.values.speech.asr;
            if !manual_enabled(current) || current.input_mode != preferences.input_mode {
                break Some("capture_cancelled");
            }
        }
        tokio::select! {
            biased;
            _ = stop.cancelled() => return,
            result = activity.changed() => if result.is_err() { return; },
            result = observer.changed() => if result.is_err() { break Some("capture_cancelled"); },
            _ = tokio::time::sleep_until(deadline.unwrap_or_else(Instant::now)), if deadline.is_some() => {
                break Some("capture_connection_lost");
            },
            result = settings_updates.changed() => if result.is_err() { break Some("capture_cancelled"); },
        }
    };
    if stop.is_cancelled() {
        return;
    }
    match error {
        Some(error) => deliver(
            &output,
            &connection,
            key.status("cancelled", false, 3, 0, Some(error)),
        ),
        None => {
            let text = buffer
                .0
                .lock()
                .map(|mut buffer| std::mem::take(&mut *buffer))
                .unwrap_or_default();
            if !text.is_empty() {
                deliver(&output, &connection, key.text(text, &preferences));
            }
            deliver(
                &output,
                &connection,
                key.status("completed", false, 3, 0, None),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::ticket::SpeechStream;

    #[tokio::test]
    async fn scoped_transcripts_accumulate_once_and_preserve_unity_capture_identity() {
        let buffer = TranscriptBuffer::default();
        let stream = SpeechStream::new(CancellationToken::new());
        let ticket = stream.ticket();
        let first = Transcript {
            text: "hello".into(),
            language: None,
        };
        buffer.reply(&ticket, &first).await.unwrap();
        buffer.reply(&ticket, &first).await.unwrap();
        let second = stream.ticket();
        buffer
            .reply(
                &second,
                &Transcript {
                    text: "world".into(),
                    language: None,
                },
            )
            .await
            .unwrap();
        stream.invalidate();
        buffer.reply(&second, &first).await.unwrap();
        let key = CaptureKey {
            session: "session".into(),
            press: 7,
            id: Uuid::new_v4(),
        };
        let text = buffer.0.lock().unwrap().clone();
        let preferences = AsrPreferences {
            enabled: true,
            instant_send: true,
            ..Default::default()
        };
        let frame = key.text(text, &preferences);
        assert_eq!(frame["text"], "hello world");
        assert_eq!(frame["press_generation"], 7);
        assert_eq!(frame["capture_id"], key.id.simple().to_string());
        assert_eq!(frame["final"], true);
        assert_eq!(frame["autosend"], true);
        assert_eq!(frame["delay_sec"], 3.0);
        for (auto, delayed, seconds) in [
            (false, true, 0.0),
            (false, false, 0.0),
            (true, false, 0.0),
            (true, true, 2.75),
        ] {
            let settings = AsrPreferences {
                instant_send: auto,
                delayed_send: delayed,
                send_delay_ms: 2750,
                ..Default::default()
            };
            let frame = key.text("speech".into(), &settings);
            assert_eq!(frame["autosend"], auto);
            assert_eq!(frame["delay_sec"], seconds);
            assert_eq!(settings.send_delay_ms, 2750);
        }
    }
}
