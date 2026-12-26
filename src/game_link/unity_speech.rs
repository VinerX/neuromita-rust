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
        controller::{
            CaptureInput, SpeechSessionObservation, SpeechSessionPhase, SpeechSessionStamp,
        },
        session::{SpeechConversation, SpeechFuture, SpeechSessionError},
        ticket::SpeechTicket,
    },
    presentation::speech_capture::SharedSpeechCapture,
    settings::{AsrPreferences, SettingsSnapshot},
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum HoldAction {
    Press,
    Release,
    Cancel,
}

impl HoldAction {
    pub(super) fn from_wire(active: bool, cancelled: bool) -> Option<Self> {
        match (active, cancelled) {
            (true, false) => Some(Self::Press),
            (false, false) => Some(Self::Release),
            (false, true) => Some(Self::Cancel),
            (true, true) => None,
        }
    }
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
        action: HoldAction,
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
            if action == HoldAction::Press && interrupted {
                deliver(
                    output,
                    connection,
                    ack(&session, generation, false, Some("capture_cancelled")),
                );
                return;
            }
        }
        if action == HoldAction::Cancel {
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
        if action == HoldAction::Release {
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

        let Ok(settings) = services.settings.observe() else {
            deliver(
                output,
                connection,
                ack(&session, generation, false, Some("microphone_disabled")),
            );
            return;
        };
        let input = {
            let snapshot = settings.borrow();
            if snapshot.closed || !manual_enabled(&snapshot.values.speech.asr) {
                deliver(
                    output,
                    connection,
                    ack(&session, generation, false, Some("microphone_disabled")),
                );
                return;
            }
            CaptureInput::new(&snapshot.values.speech)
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
            .start_game_capture(&input, buffer.clone(), Some(key.id), stop.clone())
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
        let task = tokio::spawn(observe_capture(CaptureObservation {
            key: key.clone(),
            buffer,
            input,
            observer,
            stamp,
            activity: updates,
            stop: stop.clone(),
            output: output.clone(),
            connection: connection.clone(),
            settings_updates: settings,
        }));
        self.active = Some(Capture {
            key,
            activity,
            stop,
            task,
        });
    }
}

struct CaptureObservation {
    key: CaptureKey,
    buffer: Arc<TranscriptBuffer>,
    input: CaptureInput,
    observer: watch::Receiver<SpeechSessionObservation>,
    stamp: SpeechSessionStamp,
    activity: watch::Receiver<Option<Instant>>,
    stop: CancellationToken,
    output: mpsc::Sender<Value>,
    connection: CancellationToken,
    settings_updates: watch::Receiver<Arc<SettingsSnapshot>>,
}

async fn observe_capture(observation: CaptureObservation) {
    let CaptureObservation {
        key,
        buffer,
        input,
        mut observer,
        stamp,
        mut activity,
        stop,
        output,
        connection,
        mut settings_updates,
    } = observation;
    let _stop_capture = stop.clone().drop_guard();
    let mut allow_auto = input.preferences.instant_send;
    let error = loop {
        if stop.is_cancelled() {
            return;
        }
        let deadline = *activity.borrow_and_update();
        {
            let current = observer.borrow_and_update();
            let settings = settings_updates.borrow_and_update();
            if current.generation != stamp.generation || !input.matches(&settings) {
                break "capture_cancelled";
            }
            allow_auto &= settings.values.speech.asr.instant_send;
            match current.snapshot.phase {
                SpeechSessionPhase::Failed => break "recognition_failed",
                SpeechSessionPhase::Stopped if deadline.is_none() => {
                    let mut policy = settings.values.speech.asr.clone();
                    // A later opt-in must not submit an earlier draft.
                    policy.instant_send = allow_auto;
                    let text = buffer
                        .0
                        .lock()
                        .map(|mut b| std::mem::take(&mut *b))
                        .unwrap_or_default();
                    if stop.is_cancelled() {
                        return;
                    }
                    if !text.is_empty() {
                        deliver(&output, &connection, key.text(text, &policy));
                    }
                    deliver(
                        &output,
                        &connection,
                        key.status("completed", false, 3, 0, None),
                    );
                    return;
                }
                SpeechSessionPhase::Stopped => break "capture_cancelled",
                _ => {}
            }
        }
        tokio::select! {
            biased;
            _ = stop.cancelled() => return,
            result = activity.changed() => if result.is_err() { return; },
            result = observer.changed() => if result.is_err() { break "capture_cancelled"; },
            _ = tokio::time::sleep_until(deadline.unwrap_or_else(Instant::now)), if deadline.is_some() => {
                break "capture_connection_lost";
            },
            result = settings_updates.changed() => if result.is_err() { break "capture_cancelled"; },
        }
    };
    if stop.is_cancelled() {
        return;
    }
    deliver(
        &output,
        &connection,
        key.status("cancelled", false, 3, 0, Some(error)),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::ticket::SpeechStream;

    async fn released_frames(
        initial_auto: bool,
        stopped_first: bool,
        change: impl FnOnce(&mut SettingsSnapshot),
    ) -> Vec<Value> {
        use crate::settings::{AppSettings, PersistenceState};
        let mut values = AppSettings::initial_profile();
        values.speech.asr = AsrPreferences {
            enabled: true,
            input_mode: "push_to_talk".into(),
            instant_send: initial_auto,
            delayed_send: false,
            ..Default::default()
        };
        values.speech.asr_model = Some(crate::settings::SpeechModelReference::rust(
            "first",
            "a".repeat(64),
        ));
        let input = CaptureInput::new(&values.speech);
        let mut snapshot = SettingsSnapshot {
            closed: false,
            revision: 1,
            values,
            persisted_revision: None,
            persistence: PersistenceState::Pending,
        };
        let (settings, updates) = watch::channel(Arc::new(snapshot.clone()));
        let mut observation = SpeechSessionObservation::default();
        observation.snapshot.phase = SpeechSessionPhase::Listening;
        let stamp = observation.stamp();
        let (session, observer) = watch::channel(observation.clone());
        let (_activity, activity) = watch::channel(None);
        let (out, mut received) = mpsc::channel(4);
        change(&mut snapshot);
        snapshot.revision += 1;
        observation.snapshot.phase = SpeechSessionPhase::Stopped;
        if stopped_first {
            session.send_replace(observation.clone());
        }
        settings.send_replace(Arc::new(snapshot));
        if !stopped_first {
            session.send_replace(observation);
        }
        let connection = CancellationToken::new();
        observe_capture(CaptureObservation {
            key: CaptureKey {
                session: "test".into(),
                press: 1,
                id: Uuid::new_v4(),
            },
            buffer: Arc::new(TranscriptBuffer(Mutex::new("draft".into()))),
            input,
            observer,
            stamp,
            activity,
            stop: connection.child_token(),
            output: out,
            connection,
            settings_updates: updates,
        })
        .await;
        let mut frames = Vec::new();
        while let Ok(frame) = received.try_recv() {
            frames.push(frame);
        }
        frames
    }

    #[tokio::test]
    async fn manual_final_uses_current_delay_and_never_promotes_a_draft() {
        for initial in [true, false] {
            let frames = released_frames(initial, initial, |s| {
                s.values.speech.asr.instant_send = !initial
            })
            .await;
            assert_eq!(frames.len(), 2);
            assert_eq!(frames[0]["text"], "draft");
            assert_eq!(frames[0]["autosend"], false);
            assert_eq!(frames[0]["delay_sec"], 0.0);
            assert_eq!(frames[1]["phase"], "completed");
        }
        let frames = released_frames(true, false, |s| {
            s.values.speech.asr.delayed_send = true;
            s.values.speech.asr.send_delay_ms = 2750;
        })
        .await;
        assert_eq!(frames[0]["autosend"], true);
        assert_eq!(frames[0]["delay_sec"], 2.75);
    }

    #[tokio::test]
    async fn manual_final_survives_language_edit_for_another_recognizer() {
        for stopped_first in [true, false] {
            let frames = released_frames(true, stopped_first, |s| {
                s.values
                    .speech
                    .asr
                    .model_languages
                    .insert("other".into(), "ru".into());
            })
            .await;
            assert_eq!(frames.len(), 2);
            assert_eq!(frames[0]["text"], "draft");
            assert_eq!(frames[1]["phase"], "completed");
        }
    }

    #[tokio::test]
    async fn manual_final_rejects_stale_input_even_when_already_stopped() {
        let changes: [fn(&mut SettingsSnapshot); 6] = [
            |s| s.closed = true,
            |s| s.values.speech.asr.enabled = false,
            |s| s.values.speech.asr.input_mode = "radio".into(),
            |s| s.values.speech.asr.device_id.push_str("-other"),
            |s| {
                s.values.speech.asr_model = Some(crate::settings::SpeechModelReference::rust(
                    "other",
                    "a".repeat(64),
                ))
            },
            |s| {
                s.values
                    .speech
                    .asr
                    .model_languages
                    .insert("first".into(), "ru".into());
            },
        ];
        for change in changes {
            for stopped_first in [true, false] {
                let frames = released_frames(true, stopped_first, change).await;
                assert_eq!(frames.len(), 1);
                assert_eq!(frames[0]["phase"], "cancelled");
                assert!(frames[0].get("text").is_none());
            }
        }
    }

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
