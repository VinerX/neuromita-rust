//! Speech session: captured PCM16 -> VAD/PTT -> ASR -> player message -> reply -> playback.
//! One application-owned worker performs transcript dispatch; the capture path is bounded.

use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use thiserror::Error;
use tokio::{
    sync::{mpsc, watch},
    time::timeout,
};
use tokio_util::sync::CancellationToken;

use crate::{
    ai_contract::speech::{AsrStreamInput, AsrStreamingCapability, Transcript},
    character::CharacterId,
    interaction::UserInput,
    request::{
        ChatApiState, ReplyRequest, RequestHandle, RequestOutcome, RequestSource, RequestState,
    },
    voice::AudioArtifact,
};

use super::{
    device::{AudioCapture, AudioPlayback, DeviceError},
    segment::{SegmentError, SpeechSegment, SpeechSegmenter, VoiceGate},
    ticket::{InputGuard, SpeechStream, SpeechTicket},
};

#[derive(Debug, Error)]
pub enum SpeechSessionError {
    #[error(transparent)]
    Audio(#[from] DeviceError),
    #[error(transparent)]
    Segment(#[from] SegmentError),
    #[error("ASR failed: {0}")]
    Asr(String),
    #[error("ASR failed: {0}")]
    AsrTransport(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[error("conversation failed: {0}")]
    Conversation(String),
    #[error("speech dispatch channel was closed")]
    DispatchClosed,
    #[error("speech processing queue is full")]
    QueueFull,
    #[error("speech task failed: {0}")]
    Task(String),
}

impl SpeechSessionError {
    pub(crate) fn asr_transport(error: impl std::error::Error + Send + Sync + 'static) -> Self {
        Self::AsrTransport(Box::new(error))
    }
}

pub type SpeechFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, SpeechSessionError>> + Send + 'a>>;

pub trait SpeechTranscriber: Send + Sync {
    fn transcribe<'a>(&'a self, wav: &'a [u8]) -> SpeechFuture<'a, Transcript>;

    fn recover_stream(&self) -> SpeechFuture<'_, ()> {
        Box::pin(async {
            Err(SpeechSessionError::Asr(
                "ASR recovery is unavailable".into(),
            ))
        })
    }

    fn streaming_capability(&self) -> SpeechFuture<'_, Option<AsrStreamingCapability>> {
        Box::pin(async { Ok(None) })
    }

    fn transcribe_stream<'a>(
        &'a self,
        _input: mpsc::Receiver<AsrStreamInput>,
        _partial: &'a watch::Sender<String>,
        _stop: &'a CancellationToken,
    ) -> SpeechFuture<'a, Transcript> {
        Box::pin(async { Err(SpeechSessionError::Asr("Streaming is not supported".into())) })
    }
}

pub trait SpeechConversation: Send + Sync {
    fn partial(&self, _ticket: &SpeechTicket, _text: Option<&str>) {}
    fn reply_streamed<'a>(
        &'a self,
        ticket: &'a SpeechTicket,
        transcript: &'a Transcript,
    ) -> SpeechFuture<'a, Option<AudioArtifact>> {
        self.reply(ticket, transcript)
    }
    fn reply<'a>(
        &'a self,
        ticket: &'a SpeechTicket,
        transcript: &'a Transcript,
    ) -> SpeechFuture<'a, Option<AudioArtifact>>;
}

struct CancelUnfinished<'a> {
    request: &'a RequestHandle,
    finished: bool,
}

impl Drop for CancelUnfinished<'_> {
    fn drop(&mut self) {
        if !self.finished {
            self.request.cancel();
        }
    }
}

pub struct ChatReplyTarget {
    api: Arc<ChatApiState>,
    character: CharacterId,
    source: RequestSource,
}

impl ChatReplyTarget {
    pub(crate) fn bound(
        api: Arc<ChatApiState>,
        character: CharacterId,
        source: RequestSource,
    ) -> Self {
        Self {
            api,
            character,
            source,
        }
    }
}

impl SpeechConversation for ChatReplyTarget {
    fn reply<'a>(
        &'a self,
        ticket: &'a SpeechTicket,
        transcript: &'a Transcript,
    ) -> SpeechFuture<'a, Option<AudioArtifact>> {
        Box::pin(async move {
            let input = UserInput::new(transcript.text.clone())
                .map_err(|error| SpeechSessionError::Conversation(error.to_string()))?;
            let Some(handle) = ticket.admit(|| {
                let event = self.api.publish_message(self.character, input)?;
                self.api
                    .send(ReplyRequest::new(self.character, event, self.source))
            }) else {
                return Ok(None);
            };
            let handle =
                handle.map_err(|error| SpeechSessionError::Conversation(error.to_string()))?;
            let mut cancellation = CancelUnfinished {
                request: &handle,
                finished: false,
            };
            let snapshot = handle
                .wait()
                .await
                .map_err(|error| SpeechSessionError::Conversation(error.to_string()))?;
            cancellation.finished = true;
            match &snapshot.state {
                RequestState::Finished(RequestOutcome::Success(result)) => Ok(result.audio.clone()),
                RequestState::Finished(RequestOutcome::VoiceGenerationFailed { error, .. }) => {
                    Err(SpeechSessionError::Conversation(error.to_string()))
                }
                RequestState::Finished(RequestOutcome::TextGenerationFailed(error)) => {
                    Err(SpeechSessionError::Conversation(error.to_string()))
                }
                RequestState::Finished(RequestOutcome::InternalError(error)) => {
                    Err(SpeechSessionError::Conversation(error.to_string()))
                }
                RequestState::Cancelled => {
                    Err(SpeechSessionError::Conversation("reply cancelled".into()))
                }
                _ => Err(SpeechSessionError::Conversation(
                    "reply has no terminal outcome".into(),
                )),
            }
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeechControl {
    PushToTalk(bool),
    FinishHold,
    Reset,
    CancelPlayback,
}

struct PlaybackState(Arc<AtomicBool>);
impl Drop for PlaybackState {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

enum RecognitionInput {
    Batch(SpeechSegment),
    Streaming(mpsc::Receiver<AsrStreamInput>),
    EndTurn,
}

struct QueuedSegment {
    input: RecognitionInput,
    ticket: Arc<SpeechTicket>,
    rollover: Arc<AtomicBool>,
}

const STREAM_PACKET_QUEUE: usize = 128;

struct StreamFeed {
    send: mpsc::Sender<AsrStreamInput>,
    sent: usize,
    cancel: CancellationToken,
    rollover: Arc<AtomicBool>,
}

struct CaptureDispatch {
    capability: Option<AsrStreamingCapability>,
    minimum: usize,
    active: Option<StreamFeed>,
    silent_prefix: usize,
    pre_roll: usize,
    turn: Option<Arc<SpeechTicket>>,
}

impl CaptureDispatch {
    fn new(
        capability: Option<AsrStreamingCapability>,
        bounds: (usize, usize),
        pre_roll: usize,
    ) -> Result<Self, SpeechSessionError> {
        if let Some(cap) = capability
            && (cap.sample_rate_hz != super::vad::SAMPLE_RATE_HZ
                || cap.max_packet_samples == 0
                || bounds.1 > cap.max_utterance_samples)
        {
            return Err(SpeechSessionError::Asr(
                "Capture limits exceed negotiated ASR streaming capability".into(),
            ));
        }
        Ok(Self {
            capability,
            minimum: bounds.0,
            active: None,
            silent_prefix: 0,
            pre_roll,
            turn: None,
        })
    }

    fn reset(&mut self) {
        self.silent_prefix = 0;
        if let Some(ticket) = self.turn.take() {
            ticket.cancellation().cancel();
        }
        if let Some(feed) = self.active.take() {
            feed.cancel.cancel();
        }
    }

    #[cfg(test)]
    fn step(
        &mut self,
        completed: Option<SpeechSegment>,
        pending: &[i16],
        queue: &mpsc::Sender<QueuedSegment>,
        stream: &Arc<SpeechStream>,
    ) -> Result<(), SpeechSessionError> {
        self.step_chunk(completed, pending, false, queue, stream)
    }

    fn step_chunk(
        &mut self,
        completed: Option<SpeechSegment>,
        pending: &[i16],
        continues: bool,
        queue: &mpsc::Sender<QueuedSegment>,
        stream: &Arc<SpeechStream>,
    ) -> Result<(), SpeechSessionError> {
        let finished = completed.is_some();
        let samples = completed.as_ref().map_or(pending, |s| s.samples.as_slice());
        if finished
            && !continues
            && self.active.is_none()
            && samples.iter().all(|&s| s == 0)
            && self.turn.is_some()
        {
            // The final remainder may contain only hangover, including a key
            // release on the exact transport boundary. Close the logical turn
            // without sending a second silence-only request to the model.
            let ticket = self.turn.take().unwrap();
            self.silent_prefix = 0;
            return queue
                .try_send(QueuedSegment {
                    input: RecognitionInput::EndTurn,
                    ticket,
                    rollover: Arc::new(AtomicBool::new(false)),
                })
                .map_err(queue_error);
        }
        let Some(cap) = self.capability else {
            if let Some(segment) = completed
                && segment.samples.iter().any(|&s| s != 0)
            {
                let ticket = Arc::clone(self.turn.get_or_insert_with(|| Arc::new(stream.ticket())));
                if !continues {
                    self.turn = None;
                }
                queue
                    .try_send(QueuedSegment {
                        input: RecognitionInput::Batch(segment),
                        ticket,
                        rollover: Arc::new(AtomicBool::new(continues)),
                    })
                    .map_err(queue_error)?;
            }
            return Ok(());
        };
        if samples.is_empty() {
            if !continues {
                self.reset();
            }
            return Ok(());
        }
        let packet = cap.max_packet_samples.min(1024);
        if self.active.is_none() {
            if !finished && samples.len() < self.minimum {
                return Ok(());
            }
            // Digital zero is provably empty input, not a VAD or amplitude
            // threshold. Inspect only newly appended samples. On opening a
            // stream, retain the configured pre-roll and all nonzero samples.
            let uninspected = samples.get(self.silent_prefix..).ok_or_else(|| {
                SpeechSessionError::Asr("ASR silence scan cursor regressed".into())
            })?;
            let Some(first_signal) = uninspected.iter().position(|&sample| sample != 0) else {
                self.silent_prefix = if finished { 0 } else { samples.len() };
                return Ok(());
            };
            // Do not enqueue an arbitrarily long backlog of proven zeros on
            // late onset. Leave room in the queue for new samples and Finish.
            let keep_zeros = self.pre_roll.min((STREAM_PACKET_QUEUE / 2) * packet);
            let start = (self.silent_prefix + first_signal).saturating_sub(keep_zeros);
            self.silent_prefix = 0;
            let (send, receive) = mpsc::channel(STREAM_PACKET_QUEUE);
            let ticket = Arc::clone(self.turn.get_or_insert_with(|| Arc::new(stream.ticket())));
            let cancel = ticket.cancellation();
            let rollover = Arc::new(AtomicBool::new(false));
            queue
                .try_send(QueuedSegment {
                    input: RecognitionInput::Streaming(receive),
                    ticket,
                    rollover: Arc::clone(&rollover),
                })
                .map_err(queue_error)?;
            self.active = Some(StreamFeed {
                send,
                sent: start,
                cancel,
                rollover,
            });
        }
        let feed = self.active.as_mut().expect("stream feed admitted");
        if feed.sent > samples.len() {
            return Err(SpeechSessionError::Asr(
                "ASR capture packet cursor regressed".into(),
            ));
        }
        while samples.len() - feed.sent >= packet || (finished && feed.sent < samples.len()) {
            let end = (feed.sent + packet).min(samples.len());
            match feed
                .send
                .try_send(AsrStreamInput::Samples(samples[feed.sent..end].to_vec()))
            {
                Ok(()) => {}
                // Keep the unsent cursor while capture owns the bounded PCM
                // segment; let the worker acknowledge or reach its deadline.
                Err(mpsc::error::TrySendError::Full(_)) if !finished => return Ok(()),
                Err(error) => return Err(queue_error(error)),
            }
            feed.sent = end;
        }
        if finished {
            feed.rollover.store(continues, Ordering::Release);
            feed.send
                .try_send(AsrStreamInput::Finish)
                .map_err(queue_error)?;
            self.active = None;
            if !continues {
                self.turn = None;
            }
        }
        Ok(())
    }
}

fn queue_error<T>(error: mpsc::error::TrySendError<T>) -> SpeechSessionError {
    match error {
        mpsc::error::TrySendError::Full(_) => SpeechSessionError::QueueFull,
        mpsc::error::TrySendError::Closed(_) => SpeechSessionError::DispatchClosed,
    }
}

struct PartialProjection<'a> {
    destination: &'a dyn SpeechConversation,
    ticket: &'a SpeechTicket,
}
impl Drop for PartialProjection<'_> {
    fn drop(&mut self) {
        self.destination.partial(self.ticket, None);
    }
}

async fn recognize_stream(
    transcriber: &dyn SpeechTranscriber,
    conversation: &dyn SpeechConversation,
    ticket: &SpeechTicket,
    input: mpsc::Receiver<AsrStreamInput>,
    stop: &CancellationToken,
) -> Result<Transcript, SpeechSessionError> {
    let (partial, mut updates) = watch::channel(String::new());
    let _projection = PartialProjection {
        destination: conversation,
        ticket,
    };
    let mut inference = transcriber.transcribe_stream(input, &partial, stop);
    loop {
        tokio::select! {
            biased;
            result = &mut inference => return result,
            changed = updates.changed() => {
                if changed.is_err() { return inference.await; }
                let text = updates.borrow_and_update().clone();
                if !stop.is_cancelled() && ticket.is_current() { conversation.partial(ticket, Some(&text)); }
            }
        }
    }
}

fn append_turn_text(prefix: &mut Transcript, next: Transcript) {
    // Match the presenter's maximum transcript size and bound indefinitely
    // held input. Never split UTF-8 while retaining a bounded text prefix.
    const MAX_TEXT: usize = 65_536;
    let suffix = next.text.trim();
    if suffix.is_empty() {
        return;
    }
    if prefix.language.is_none() {
        prefix.language = next.language;
    }
    if !prefix.text.is_empty() && prefix.text.len() < MAX_TEXT {
        prefix.text.push(' ');
    }
    let mut take = MAX_TEXT.saturating_sub(prefix.text.len()).min(suffix.len());
    while !suffix.is_char_boundary(take) {
        take -= 1;
    }
    prefix.text.push_str(&suffix[..take]);
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(crate) enum AsrCaptureHealth {
    Recovering,
    Healthy,
    Unavailable,
}

pub(crate) const STREAM_RECOVERY_ATTEMPT_LIMIT: u8 = 1;

#[derive(Clone)]
pub struct SpeechInputHandler {
    input: Option<InputGuard>,
    transcriber: Arc<dyn SpeechTranscriber>,
    conversation: Arc<dyn SpeechConversation>,
    playback: Arc<dyn AudioPlayback>,
}

impl SpeechInputHandler {
    pub fn new(
        transcriber: Arc<dyn SpeechTranscriber>,
        conversation: Arc<dyn SpeechConversation>,
        playback: Arc<dyn AudioPlayback>,
    ) -> Self {
        Self {
            input: None,
            transcriber,
            conversation,
            playback,
        }
    }

    pub(super) fn with_input(mut self, current: InputGuard) -> Self {
        self.input = Some(current);
        self
    }

    pub async fn run<G: VoiceGate + 'static>(
        self,
        capture: impl AudioCapture,
        segmenter: SpeechSegmenter<G>,
        controls: mpsc::Receiver<SpeechControl>,
        stop: CancellationToken,
    ) -> Result<(), SpeechSessionError> {
        self.run_with_drain_timeout(capture, segmenter, controls, stop, Duration::from_secs(30))
            .await
    }

    async fn run_with_drain_timeout<G: VoiceGate + 'static>(
        self,
        capture: impl AudioCapture,
        segmenter: SpeechSegmenter<G>,
        controls: mpsc::Receiver<SpeechControl>,
        stop: CancellationToken,
        drain_timeout: Duration,
    ) -> Result<(), SpeechSessionError> {
        self.run_with_health(capture, segmenter, controls, stop, drain_timeout, |_| {})
            .await
    }

    pub(crate) async fn run_with_health<G: VoiceGate + 'static>(
        self,
        mut capture: impl AudioCapture,
        mut segmenter: SpeechSegmenter<G>,
        mut controls: mpsc::Receiver<SpeechControl>,
        stop: CancellationToken,
        drain_timeout: Duration,
        report_health: impl Fn(AsrCaptureHealth) + Send,
    ) -> Result<(), SpeechSessionError> {
        let capability = tokio::select! {
            biased;
            _ = stop.cancelled() => return Ok(()),
            result = self.transcriber.streaming_capability() => result?,
        };
        let mut dispatch = CaptureDispatch::new(
            capability,
            segmenter.streaming_bounds(),
            segmenter.pre_roll_samples(),
        )?;
        let stream = SpeechStream::with_input(stop.clone(), self.input);
        let (send, mut receive) = mpsc::channel::<QueuedSegment>(2);
        let worker_stop = stop.clone();
        let capture_stream = Arc::clone(&stream);
        let worker_stream = Arc::clone(&stream);
        let (health_tx, mut health_rx) = mpsc::channel(4);
        let playing = Arc::new(AtomicBool::new(false));
        let worker_playing = Arc::clone(&playing);
        let playback_token = Arc::new(Mutex::new(None::<CancellationToken>));
        let worker_playback_token = Arc::clone(&playback_token);
        let active_turn = Arc::new(Mutex::new(None::<CancellationToken>));
        let worker_active_turn = Arc::clone(&active_turn);
        let worker = tokio::spawn(async move {
            let mut restart_attempts = 0;
            let mut pending_turn: Option<(uuid::Uuid, Transcript)> = None;
            while let Some(QueuedSegment {
                input,
                ticket,
                rollover,
            }) = receive.recv().await
            {
                if worker_stop.is_cancelled() {
                    return Ok(());
                }
                if !ticket.is_current() {
                    continue;
                }
                let turn_stop = ticket.cancellation().child_token();
                if let Ok(mut active) = worker_active_turn.lock() {
                    *active = Some(turn_stop.clone());
                }
                if pending_turn
                    .as_ref()
                    .is_some_and(|(id, _)| *id != ticket.id())
                {
                    pending_turn = None;
                }
                let streamed = capability.is_some();
                let transcript = match input {
                    RecognitionInput::EndTurn => Transcript {
                        text: String::new(),
                        language: None,
                    },
                    RecognitionInput::Batch(segment) => {
                        let wav = segment.as_wav()?;
                        tokio::select! {
                            biased;
                            _ = turn_stop.cancelled() => continue,
                            _ = worker_stop.cancelled() => return Ok(()),
                            result = self.transcriber.transcribe(&wav) => result?,
                        }
                    }
                    RecognitionInput::Streaming(input) => {
                        let result = recognize_stream(
                            self.transcriber.as_ref(),
                            self.conversation.as_ref(),
                            &ticket,
                            input,
                            &turn_stop,
                        )
                        .await;
                        if let Err(SpeechSessionError::AsrTransport(_)) = &result {
                            // Drop the damaged turn, not the capture task. The
                            // failed process has already been invalidated.
                            pending_turn = None;
                            worker_stream.invalidate();
                            if worker_stop.is_cancelled() {
                                return Ok(());
                            }
                            if restart_attempts >= STREAM_RECOVERY_ATTEMPT_LIMIT {
                                let _ = health_tx.try_send(AsrCaptureHealth::Unavailable);
                                continue;
                            }
                            restart_attempts += 1;
                            let _ = health_tx.try_send(AsrCaptureHealth::Recovering);
                            let recovery = tokio::select! {
                                biased;
                                _ = worker_stop.cancelled() => return Ok(()),
                                result = timeout(Duration::from_secs(45), self.transcriber.recover_stream()) => result,
                            };
                            let event = if matches!(recovery, Ok(Ok(()))) {
                                AsrCaptureHealth::Healthy
                            } else {
                                AsrCaptureHealth::Unavailable
                            };
                            let _ = health_tx.try_send(event);
                            continue;
                        }
                        if turn_stop.is_cancelled() || !ticket.is_current() {
                            continue;
                        }
                        result?
                    }
                };
                let transcript = if let Some((_, mut prefix)) = pending_turn.take() {
                    append_turn_text(&mut prefix, transcript);
                    prefix
                } else {
                    transcript
                };
                if rollover.load(Ordering::Acquire) {
                    pending_turn = Some((ticket.id(), transcript));
                    continue;
                }
                if transcript.text.trim().is_empty() {
                    continue;
                }
                let reply = if streamed {
                    self.conversation.reply_streamed(&ticket, &transcript)
                } else {
                    self.conversation.reply(&ticket, &transcript)
                };
                let audio = tokio::select! {
                    biased;
                    _ = turn_stop.cancelled() => continue,
                    _ = worker_stop.cancelled() => return Ok(()),
                    result = reply => result?,
                };
                if let Some(audio) = audio {
                    let playing_token = turn_stop.child_token();
                    if let Ok(mut active) = worker_playback_token.lock() {
                        *active = Some(playing_token.clone());
                    }
                    worker_playing.store(true, Ordering::Release);
                    let _playing = PlaybackState(Arc::clone(&worker_playing));
                    let result = self.playback.play(audio, playing_token).await;
                    if let Ok(mut active) = worker_playback_token.lock() {
                        *active = None;
                    }
                    result?;
                }
                if let Ok(mut active) = worker_active_turn.lock() {
                    *active = None;
                }
            }
            Ok::<(), SpeechSessionError>(())
        });
        let mut worker = tokio_util::task::AbortOnDropHandle::new(worker);
        let mut worker_finished = None;
        let mut controls_open = true;
        let mut asr_ready = true;
        let mut health_open = true;
        let capture_result = loop {
            tokio::select! {
                biased;
                _ = stop.cancelled() => break Ok(()),
                result = &mut worker => {
                    worker_finished = Some(result);
                    break Ok(());
                }
                health = health_rx.recv(), if health_open => {
                    if let Some(health) = health {
                        asr_ready = health == AsrCaptureHealth::Healthy;
                        if !asr_ready {
                            dispatch.reset();
                            segmenter.discard_failed_utterance();
                        }
                        report_health(health);
                    } else { health_open = false; }
                }
                control = controls.recv(), if controls_open => {
                    match control {
                        Some(command @ (SpeechControl::PushToTalk(_) | SpeechControl::FinishHold)) => {
                            let finish = command == SpeechControl::FinishHold;
                            let pressed = command == SpeechControl::PushToTalk(true);
                            let new_press = pressed && !segmenter.is_pressed();
                            if new_press {
                                capture_stream.invalidate();
                                dispatch.reset();
                            }
                            if new_press && let Ok(active) = active_turn.lock()
                                && let Some(token) = active.as_ref() { token.cancel(); }
                            if new_press && let Ok(active) = playback_token.lock()
                                && let Some(token) = active.as_ref() {
                                    token.cancel();
                            }
                            let completed = segmenter.set_pressed(pressed);
                            if !asr_ready {
                                if finish { break Err(SpeechSessionError::Asr("recognition unavailable at capture release".into())); }
                                continue;
                            }
                            if let Err(error) = dispatch.step_chunk(completed, segmenter.pending_samples(), segmenter.continues(), &send, &capture_stream) {
                                if finish { break Err(error); }
                                match error {
                                    SpeechSessionError::QueueFull => {
                                        dispatch.reset();
                                        segmenter.discard_failed_utterance();
                                    }
                                    SpeechSessionError::DispatchClosed => {
                                        // Let the worker classify the failure before
                                        // cancelling its generation in the status arm.
                                        dispatch.active = None;
                                        dispatch.turn = None;
                                        dispatch.silent_prefix = 0;
                                        segmenter.discard_failed_utterance();
                                    }
                                    other => break Err(other),
                                }
                            }
                            if finish { break Ok(()); }
                        }
                        Some(SpeechControl::Reset | SpeechControl::CancelPlayback) => {
                            capture_stream.invalidate();
                            if let Ok(active) = active_turn.lock()
                                && let Some(token) = active.as_ref() { token.cancel(); }
                            if let Ok(active) = playback_token.lock()
                                && let Some(token) = active.as_ref() {
                                    token.cancel();
                            }
                            segmenter.reset();
                            dispatch.reset();
                        },
                        None => controls_open = false,
                    }
                }
                frame = capture.next_frame() => {
                    match frame {
                        Ok(Some(frame)) => {
                            if !asr_ready { segmenter.observe_discarded(&frame); continue; }
                            if playing.load(Ordering::Acquire) {
                                segmenter.suppress_playback_echo();
                                dispatch.reset();
                                continue;
                            }
                            let completed = segmenter.process(frame);
                            if let Err(error) = dispatch.step_chunk(completed, segmenter.pending_samples(), segmenter.continues(), &send, &capture_stream) {
                                match error {
                                    SpeechSessionError::QueueFull => {
                                        dispatch.reset();
                                        segmenter.discard_failed_utterance();
                                    }
                                    SpeechSessionError::DispatchClosed => {
                                        // Let the worker classify the failure before
                                        // cancelling its generation in the status arm.
                                        dispatch.active = None;
                                        dispatch.turn = None;
                                        dispatch.silent_prefix = 0;
                                        segmenter.discard_failed_utterance();
                                    }
                                    other => break Err(other),
                                }
                            }
                        }
                        Ok(None) => {
                            if !asr_ready { break Ok(()); }
                            let completed = segmenter.flush();
                            if let Err(error) = dispatch.step_chunk(completed, segmenter.pending_samples(), segmenter.continues(), &send, &capture_stream) {
                                match error {
                                    SpeechSessionError::QueueFull => {
                                        dispatch.reset();
                                        segmenter.discard_failed_utterance();
                                    }
                                    SpeechSessionError::DispatchClosed => {
                                        // Let the worker classify the failure before
                                        // cancelling its generation in the status arm.
                                        dispatch.active = None;
                                        dispatch.turn = None;
                                        dispatch.silent_prefix = 0;
                                        segmenter.discard_failed_utterance();
                                    }
                                    other => break Err(other),
                                }
                            }
                            break Ok(());
                        }
                        Err(error) => break Err(error.into()),
                    }
                }
            }
        };
        dispatch.reset();
        drop(capture);
        drop(send);
        if capture_result.is_err() || stop.is_cancelled() {
            stop.cancel();
            if capability.is_none() {
                worker.abort();
            }
        }
        let dispatch = match match worker_finished {
            Some(result) => result,
            None => match timeout(drain_timeout, &mut worker).await {
                Ok(result) => result,
                Err(_) => {
                    stop.cancel();
                    worker.abort();
                    return Err(SpeechSessionError::Task(
                        "speech dispatch drain exceeded 30 seconds".into(),
                    ));
                }
            },
        } {
            Ok(result) => result,
            Err(error) if stop.is_cancelled() && error.is_cancelled() => Ok(()),
            Err(error) => Err(SpeechSessionError::Task(error.to_string())),
        };
        capture_result?;
        dispatch
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::{
        device::{DeviceFuture, SilentPlayback},
        segment::{SegmentConfig, SpeechMode},
        vad::{FRAME_SAMPLES, MonoPcm16Frame, VoiceDecision},
    };
    use std::sync::Mutex;

    #[test]
    fn streaming_silence_gate_preserves_quiet_onset_and_tail_after_empty_rollover() {
        let cap = AsrStreamingCapability {
            sample_rate_hz: super::super::vad::SAMPLE_RATE_HZ,
            max_packet_samples: 4,
            max_utterance_samples: 16,
        };
        let mut dispatch = CaptureDispatch::new(Some(cap), (4, 16), 4).unwrap();
        let stream = SpeechStream::new(CancellationToken::new());
        let (send, mut receive) = mpsc::channel(8);

        let zero = [0; 16];
        for count in 1..16 {
            dispatch.step(None, &zero[..count], &send, &stream).unwrap();
        }
        assert_eq!(dispatch.silent_prefix, 15);
        dispatch
            .step(
                Some(SpeechSegment {
                    samples: zero.to_vec(),
                }),
                &[],
                &send,
                &stream,
            )
            .unwrap();
        assert_eq!(dispatch.silent_prefix, 0);
        assert!(receive.try_recv().is_err());

        let quiet = [0, 0, 0, 0, 1, -1, 0];
        dispatch.step(None, &quiet[..4], &send, &stream).unwrap();
        dispatch.step(None, &quiet[..5], &send, &stream).unwrap();
        let RecognitionInput::Streaming(mut pcm) = receive.try_recv().unwrap().input else {
            panic!("expected streaming input");
        };
        assert!(matches!(pcm.try_recv().unwrap(), AsrStreamInput::Samples(v) if v == quiet[..4]));
        dispatch
            .step(
                Some(SpeechSegment {
                    samples: quiet.to_vec(),
                }),
                &[],
                &send,
                &stream,
            )
            .unwrap();
        assert!(matches!(pcm.try_recv().unwrap(), AsrStreamInput::Samples(v) if v == quiet[4..]));
        assert!(matches!(pcm.try_recv().unwrap(), AsrStreamInput::Finish));
        dispatch
            .step(
                Some(SpeechSegment {
                    samples: vec![0; 4],
                }),
                &[],
                &send,
                &stream,
            )
            .unwrap();
        assert!(receive.try_recv().is_err());

        dispatch.step(None, &zero[..8], &send, &stream).unwrap();
        dispatch.reset();
        dispatch
            .step(
                Some(SpeechSegment {
                    samples: vec![1, 0, 0, 0],
                }),
                &[],
                &send,
                &stream,
            )
            .unwrap();
        assert!(matches!(
            receive.try_recv().unwrap().input,
            RecognitionInput::Streaming(_)
        ));
    }

    #[test]
    fn streaming_silence_gate_opens_late_onset_without_queueing_far_zeros() {
        let cap = AsrStreamingCapability {
            sample_rate_hz: super::super::vad::SAMPLE_RATE_HZ,
            max_packet_samples: 4,
            max_utterance_samples: 1024,
        };
        let mut dispatch = CaptureDispatch::new(Some(cap), (4, 1024), 4).unwrap();
        let stream = SpeechStream::new(CancellationToken::new());
        let (send, mut receive) = mpsc::channel(8);
        let mut samples = vec![0; 1000];
        dispatch.step(None, &samples, &send, &stream).unwrap();
        assert!(receive.try_recv().is_err());
        let signal = [1, -1, 0, 0];
        samples.extend_from_slice(&signal);
        dispatch
            .step(Some(SpeechSegment { samples }), &[], &send, &stream)
            .unwrap();
        let RecognitionInput::Streaming(mut pcm) = receive.try_recv().unwrap().input else {
            panic!("expected streaming input");
        };
        assert!(matches!(pcm.try_recv().unwrap(), AsrStreamInput::Samples(v) if v == [0; 4]));
        assert!(matches!(pcm.try_recv().unwrap(), AsrStreamInput::Samples(v) if v == signal));
        assert!(matches!(pcm.try_recv().unwrap(), AsrStreamInput::Finish));
    }

    #[test]
    fn batch_silence_gate_rejects_only_exact_zero() {
        let mut dispatch = CaptureDispatch::new(None, (4, 16), 4).unwrap();
        let stream = SpeechStream::new(CancellationToken::new());
        let (send, mut receive) = mpsc::channel(8);
        dispatch
            .step(
                Some(SpeechSegment {
                    samples: vec![0; 8],
                }),
                &[],
                &send,
                &stream,
            )
            .unwrap();
        assert!(receive.try_recv().is_err());
        let quiet = vec![0, -1, 0, 0];
        dispatch
            .step(
                Some(SpeechSegment {
                    samples: quiet.clone(),
                }),
                &[],
                &send,
                &stream,
            )
            .unwrap();
        assert!(
            matches!(receive.try_recv().unwrap().input, RecognitionInput::Batch(v) if v.samples == quiet)
        );
    }

    struct Gate;
    impl VoiceGate for Gate {
        fn inspect(&mut self, f: &MonoPcm16Frame) -> VoiceDecision {
            VoiceDecision {
                probability: f32::from(f[0] != 0),
                speech: f[0] != 0,
            }
        }
        fn reset(&mut self) {}
    }
    struct Capture(Vec<MonoPcm16Frame>);
    impl AudioCapture for Capture {
        fn next_frame(&mut self) -> DeviceFuture<'_, Option<MonoPcm16Frame>> {
            Box::pin(async {
                Ok(if self.0.is_empty() {
                    None
                } else {
                    Some(self.0.remove(0))
                })
            })
        }
    }
    struct Asr;
    impl SpeechTranscriber for Asr {
        fn transcribe<'a>(&'a self, bytes: &'a [u8]) -> SpeechFuture<'a, Transcript> {
            Box::pin(async move {
                assert_eq!(&bytes[0..4], b"RIFF");
                Ok(Transcript {
                    text: "hello from microphone".into(),
                    language: Some("en".into()),
                })
            })
        }
    }
    struct Chat(Arc<Mutex<Vec<String>>>);
    impl SpeechConversation for Chat {
        fn reply<'a>(
            &'a self,
            ticket: &'a SpeechTicket,
            transcript: &'a Transcript,
        ) -> SpeechFuture<'a, Option<AudioArtifact>> {
            Box::pin(async move {
                ticket.admit(|| self.0.lock().unwrap().push(transcript.text.clone()));
                Ok(None)
            })
        }
    }
    #[tokio::test]
    async fn automatic_session_sends_single_segment_through_asr_and_chat() {
        let delivered = Arc::new(Mutex::new(Vec::new()));
        let frames = [
            vec![[0; FRAME_SAMPLES]; 4],
            vec![[100; FRAME_SAMPLES]; 5],
            vec![[0; FRAME_SAMPLES]; 4],
        ]
        .concat();
        let config = SegmentConfig {
            mode: SpeechMode::Automatic,
            pre_roll_frames: 3,
            start_voice_frames: 2,
            end_silence_frames: 3,
            min_segment_frames: 2,
            max_segment_frames: 25,
        };
        let session = SpeechInputHandler::new(
            Arc::new(Asr),
            Arc::new(Chat(Arc::clone(&delivered))),
            Arc::new(SilentPlayback),
        );
        let (_send, controls) = mpsc::channel(2);
        session
            .run(
                Capture(frames),
                SpeechSegmenter::new(Gate, config).unwrap(),
                controls,
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(&*delivered.lock().unwrap(), &["hello from microphone"]);
    }

    #[tokio::test]
    async fn stopping_capture_interrupts_pending_capability_lookup() {
        struct Pending(tokio::sync::Notify);
        impl SpeechTranscriber for Pending {
            fn transcribe<'a>(&'a self, _: &'a [u8]) -> SpeechFuture<'a, Transcript> {
                panic!("unexpected transcription")
            }
            fn streaming_capability(&self) -> SpeechFuture<'_, Option<AsrStreamingCapability>> {
                Box::pin(async {
                    self.0.notify_one();
                    std::future::pending().await
                })
            }
        }
        let pending = Arc::new(Pending(tokio::sync::Notify::new()));
        let handler = SpeechInputHandler::new(
            pending.clone(),
            Arc::new(Chat(Arc::default())),
            Arc::new(SilentPlayback),
        );
        let (_control, controls) = mpsc::channel(1);
        let stop = CancellationToken::new();
        let task = tokio::spawn(handler.run(
            Capture(Vec::new()),
            SpeechSegmenter::new(Gate, SegmentConfig::default()).unwrap(),
            controls,
            stop.clone(),
        ));
        timeout(Duration::from_secs(2), pending.0.notified())
            .await
            .unwrap();
        stop.cancel();
        timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }

    struct SignalledCapture {
        frames: mpsc::Receiver<MonoPcm16Frame>,
        consumed: mpsc::UnboundedSender<()>,
    }

    impl AudioCapture for SignalledCapture {
        fn next_frame(&mut self) -> DeviceFuture<'_, Option<MonoPcm16Frame>> {
            Box::pin(async {
                let frame = self.frames.recv().await;
                if frame.is_some() {
                    let _ = self.consumed.send(());
                }
                Ok(frame)
            })
        }
    }

    async fn feed_frames(
        frames: &mpsc::Sender<MonoPcm16Frame>,
        observed: &mut mpsc::UnboundedReceiver<()>,
        values: &[i16],
    ) {
        for &value in values {
            frames.send([value; FRAME_SAMPLES]).await.unwrap();
            timeout(Duration::from_secs(2), observed.recv())
                .await
                .unwrap()
                .unwrap();
        }
    }

    #[tokio::test]
    async fn finishing_a_scoped_hold_drains_recognition_without_device_eof() {
        let delivered = Arc::new(Mutex::new(Vec::new()));
        let handler = SpeechInputHandler::new(
            Arc::new(Asr),
            Arc::new(Chat(Arc::clone(&delivered))),
            Arc::new(SilentPlayback),
        );
        let config = SegmentConfig {
            mode: SpeechMode::PushToTalk,
            pre_roll_frames: 0,
            start_voice_frames: 2,
            end_silence_frames: 3,
            min_segment_frames: 2,
            max_segment_frames: 25,
        };
        let (frames, receive) = mpsc::channel(16);
        let (consumed, mut observed) = mpsc::unbounded_channel();
        let (control, controls) = mpsc::channel(2);
        let task = tokio::spawn(handler.run(
            SignalledCapture {
                frames: receive,
                consumed,
            },
            SpeechSegmenter::new(Gate, config).unwrap(),
            controls,
            CancellationToken::new(),
        ));
        control.send(SpeechControl::PushToTalk(true)).await.unwrap();
        feed_frames(&frames, &mut observed, &[100, 100, 100]).await;
        assert!(delivered.lock().unwrap().is_empty());
        control.send(SpeechControl::FinishHold).await.unwrap();
        timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(&*delivered.lock().unwrap(), &["hello from microphone"]);
        assert!(frames.is_closed());
    }

    #[tokio::test]
    async fn long_voice_rolls_transport_but_does_not_send_two_replies() {
        let pcm = Arc::new(Mutex::new(Vec::new()));
        let hub = Arc::new(crate::audio::transcript_bridge::SpeechTranscriptHub::default());
        let mut final_events = hub.subscribe();
        let handler = SpeechInputHandler::new(
            Arc::new(StreamingFixture(pcm.clone())),
            hub.destination(CharacterId::Crazy, 7),
            Arc::new(SilentPlayback),
        );
        let config = SegmentConfig {
            mode: SpeechMode::Automatic,
            pre_roll_frames: 0,
            start_voice_frames: 2,
            end_silence_frames: 2,
            min_segment_frames: 2,
            max_segment_frames: 4,
        };
        let (frames, receive) = mpsc::channel(16);
        let (consumed, mut observed) = mpsc::unbounded_channel();
        let (_control, controls) = mpsc::channel(2);
        let task = tokio::spawn(handler.run(
            SignalledCapture {
                frames: receive,
                consumed,
            },
            SpeechSegmenter::new(Gate, config).unwrap(),
            controls,
            CancellationToken::new(),
        ));
        feed_frames(&frames, &mut observed, &[1, 2, 3, 4, 5, 6, 7, 8]).await;
        assert!(
            final_events.try_recv().is_err(),
            "transport rollover dispatched an early reply"
        );
        feed_frames(&frames, &mut observed, &[0, 0]).await;
        let done = timeout(Duration::from_secs(2), final_events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(done.transcript.text, "hello world hello world");
        drop(frames);
        task.await.unwrap().unwrap();
        assert!(final_events.try_recv().is_err());
        let pcm = pcm.lock().unwrap();
        assert_eq!(pcm.len(), 8 * FRAME_SAMPLES);
        for (i, chunk) in pcm.as_chunks::<FRAME_SAMPLES>().0.iter().enumerate() {
            assert!(chunk.iter().all(|&v| v == i as i16 + 1));
        }
    }

    struct FaultOnce {
        calls: std::sync::atomic::AtomicUsize,
        restarts: std::sync::atomic::AtomicUsize,
    }

    impl SpeechTranscriber for FaultOnce {
        fn transcribe<'a>(&'a self, _: &'a [u8]) -> SpeechFuture<'a, Transcript> {
            panic!("batch inference in streaming mode")
        }
        fn streaming_capability(&self) -> SpeechFuture<'_, Option<AsrStreamingCapability>> {
            Box::pin(async {
                Ok(Some(AsrStreamingCapability {
                    sample_rate_hz: 16000,
                    max_packet_samples: 512,
                    max_utterance_samples: 16000,
                }))
            })
        }
        fn recover_stream(&self) -> SpeechFuture<'_, ()> {
            Box::pin(async move {
                self.restarts.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
        }
        fn transcribe_stream<'a>(
            &'a self,
            mut input: mpsc::Receiver<AsrStreamInput>,
            _: &'a watch::Sender<String>,
            _: &'a CancellationToken,
        ) -> SpeechFuture<'a, Transcript> {
            Box::pin(async move {
                let first = self.calls.fetch_add(1, Ordering::SeqCst) == 0;
                loop {
                    match input.recv().await {
                        Some(AsrStreamInput::Samples(_)) if first => {
                            return Err(SpeechSessionError::asr_transport(std::io::Error::new(
                                std::io::ErrorKind::TimedOut,
                                "stream_push: receive",
                            )));
                        }
                        Some(AsrStreamInput::Samples(_)) => {}
                        Some(AsrStreamInput::Finish) => {
                            return Ok(Transcript {
                                text: "fresh utterance".into(),
                                language: None,
                            });
                        }
                        _ => return Err(SpeechSessionError::DispatchClosed),
                    }
                }
            })
        }
    }

    #[tokio::test]
    async fn typed_push_timeout_recovers_once_without_ending_armed_capture() {
        let worker = Arc::new(FaultOnce {
            calls: 0.into(),
            restarts: 0.into(),
        });
        let hub = Arc::new(crate::audio::transcript_bridge::SpeechTranscriptHub::default());
        let mut final_events = hub.subscribe();
        let handler = SpeechInputHandler::new(
            worker.clone(),
            hub.destination(CharacterId::Crazy, 7),
            Arc::new(SilentPlayback),
        );
        let config = SegmentConfig {
            mode: SpeechMode::PushToTalk,
            pre_roll_frames: 2,
            start_voice_frames: 2,
            end_silence_frames: 2,
            min_segment_frames: 2,
            max_segment_frames: 25,
        };
        let (frames, receive) = mpsc::channel(16);
        let (consumed, mut observed) = mpsc::unbounded_channel();
        let (control, controls) = mpsc::channel(2);
        let (health, mut updates) = mpsc::unbounded_channel();
        control.send(SpeechControl::PushToTalk(true)).await.unwrap();
        let task = tokio::spawn(handler.run_with_health(
            SignalledCapture {
                frames: receive,
                consumed,
            },
            SpeechSegmenter::new(Gate, config).unwrap(),
            controls,
            CancellationToken::new(),
            Duration::from_secs(2),
            move |value| {
                health.send(value).unwrap();
            },
        ));
        feed_frames(&frames, &mut observed, &[1, 2, 3]).await;
        assert_eq!(
            timeout(Duration::from_secs(2), updates.recv())
                .await
                .unwrap(),
            Some(AsrCaptureHealth::Recovering)
        );
        assert_eq!(
            timeout(Duration::from_secs(2), updates.recv())
                .await
                .unwrap(),
            Some(AsrCaptureHealth::Healthy)
        );
        assert!(final_events.try_recv().is_err());
        feed_frames(&frames, &mut observed, &[4, 5, 6, 0, 0, 11, 12, 13, 0, 0]).await;
        let result = timeout(Duration::from_secs(2), final_events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result.transcript.text, "fresh utterance");
        assert_eq!(worker.calls.load(Ordering::SeqCst), 2);
        assert_eq!(worker.restarts.load(Ordering::SeqCst), 1);
        drop(frames);
        task.await.unwrap().unwrap();
        assert!(final_events.try_recv().is_err());
    }

    struct StreamingFixture(Arc<Mutex<Vec<i16>>>);
    impl SpeechTranscriber for StreamingFixture {
        fn transcribe<'a>(&'a self, _: &'a [u8]) -> SpeechFuture<'a, Transcript> {
            panic!("batch inference in streaming mode")
        }
        fn streaming_capability(&self) -> SpeechFuture<'_, Option<AsrStreamingCapability>> {
            Box::pin(async {
                Ok(Some(AsrStreamingCapability {
                    sample_rate_hz: 16000,
                    max_packet_samples: 512,
                    max_utterance_samples: 16000,
                }))
            })
        }
        fn transcribe_stream<'a>(
            &'a self,
            mut input: mpsc::Receiver<AsrStreamInput>,
            partial: &'a watch::Sender<String>,
            stop: &'a CancellationToken,
        ) -> SpeechFuture<'a, Transcript> {
            Box::pin(async move {
                loop {
                    tokio::select! {
                        _ = stop.cancelled() => return Err(SpeechSessionError::Asr("cancelled".into())),
                        packet = input.recv() => match packet {
                            Some(AsrStreamInput::Samples(samples)) => {
                                assert!(samples.len() <= 512);
                                self.0.lock().unwrap().extend(samples);
                                partial.send_replace("hello".into());
                            }
                            Some(AsrStreamInput::Finish) => return Ok(Transcript { text: "hello world".into(), language: None }),
                            Some(AsrStreamInput::Cancel) => return Err(SpeechSessionError::Asr("cancelled".into())),
                            None => return Err(SpeechSessionError::DispatchClosed),
                        }
                    }
                }
            })
        }
    }

    #[tokio::test]
    async fn streaming_capture_publishes_before_finish_and_admits_final_once() {
        let pcm = Arc::new(Mutex::new(Vec::new()));
        let hub = Arc::new(crate::audio::transcript_bridge::SpeechTranscriptHub::default());
        let mut partial = hub.observe_partial();
        let mut final_events = hub.subscribe();
        let session = SpeechInputHandler::new(
            Arc::new(StreamingFixture(pcm.clone())),
            hub.destination(CharacterId::Crazy, 7),
            Arc::new(SilentPlayback),
        );
        let config = SegmentConfig {
            mode: SpeechMode::Automatic,
            pre_roll_frames: 2,
            start_voice_frames: 1,
            end_silence_frames: 2,
            min_segment_frames: 2,
            max_segment_frames: 25,
        };
        let (frames, receive) = mpsc::channel(16);
        let (consumed, _observed) = mpsc::unbounded_channel();
        let (_control, controls) = mpsc::channel(2);
        let task = tokio::spawn(session.run(
            SignalledCapture {
                frames: receive,
                consumed,
            },
            SpeechSegmenter::new(Gate, config).unwrap(),
            controls,
            CancellationToken::new(),
        ));
        for value in [0, 100, 200, 300] {
            frames.send([value; FRAME_SAMPLES]).await.unwrap();
        }
        timeout(
            Duration::from_secs(2),
            partial.wait_for(|p| p.as_ref().is_some_and(|p| p.text == "hello")),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(final_events.try_recv().is_err());
        for _ in 0..2 {
            frames.send([0; FRAME_SAMPLES]).await.unwrap();
        }
        drop(frames);
        timeout(Duration::from_secs(3), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let final_event = final_events.try_recv().unwrap();
        assert_eq!(final_event.transcript.text, "hello world");
        assert!(final_event.streamed);
        assert_eq!(final_event.selection_revision, 7);
        assert!(final_events.try_recv().is_err());
        assert!(partial.borrow().is_none());
        let expected = [0, 100, 200, 300, 0, 0]
            .into_iter()
            .flat_map(|v| std::iter::repeat_n(v, FRAME_SAMPLES))
            .collect::<Vec<_>>();
        assert_eq!(*pcm.lock().unwrap(), expected);
    }

    struct BlockFirstAsr {
        calls: Arc<std::sync::atomic::AtomicUsize>,
        first_started: Arc<tokio::sync::Notify>,
    }

    impl SpeechTranscriber for BlockFirstAsr {
        fn transcribe<'a>(&'a self, _wav: &'a [u8]) -> SpeechFuture<'a, Transcript> {
            Box::pin(async move {
                let call = self.calls.fetch_add(1, Ordering::SeqCst);
                if call == 0 {
                    self.first_started.notify_one();
                    std::future::pending::<()>().await;
                }
                Ok(Transcript {
                    text: format!("utterance {call}"),
                    language: Some("en".into()),
                })
            })
        }
    }

    async fn invalidation_rejects_queued_segments_and_late_asr_before_dispatch(
        control: SpeechControl,
    ) {
        let delivered = Arc::new(Mutex::new(Vec::new()));
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let first_started = Arc::new(tokio::sync::Notify::new());
        let session = SpeechInputHandler::new(
            Arc::new(BlockFirstAsr {
                calls: Arc::clone(&calls),
                first_started: Arc::clone(&first_started),
            }),
            Arc::new(Chat(Arc::clone(&delivered))),
            Arc::new(SilentPlayback),
        );
        let config = SegmentConfig {
            mode: SpeechMode::Automatic,
            pre_roll_frames: 0,
            start_voice_frames: 2,
            end_silence_frames: 3,
            min_segment_frames: 2,
            max_segment_frames: 25,
        };
        let (frames_send, frames_receive) = mpsc::channel(64);
        let (consumed_send, mut consumed_receive) = mpsc::unbounded_channel();
        let (control_send, control_receive) = mpsc::channel(8);
        let task = tokio::spawn(session.run(
            SignalledCapture {
                frames: frames_receive,
                consumed: consumed_send,
            },
            SpeechSegmenter::new(Gate, config).unwrap(),
            control_receive,
            CancellationToken::new(),
        ));
        let utterance = [vec![[100; FRAME_SAMPLES]; 5], vec![[0; FRAME_SAMPLES]; 4]].concat();
        for frame in utterance.iter().copied().chain(utterance.iter().copied()) {
            frames_send.send(frame).await.unwrap();
        }
        for _ in 0..utterance.len() * 2 {
            tokio::time::timeout(Duration::from_secs(2), consumed_receive.recv())
                .await
                .unwrap()
                .unwrap();
        }
        tokio::time::timeout(Duration::from_secs(2), first_started.notified())
            .await
            .unwrap();
        control_send.send(control).await.unwrap();
        for &frame in &utterance {
            frames_send.send(frame).await.unwrap();
        }
        drop(frames_send);
        tokio::time::timeout(Duration::from_secs(3), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(&*delivered.lock().unwrap(), &["utterance 1"]);
    }

    #[tokio::test]
    async fn reset_rejects_queued_segments_and_late_asr_before_dispatch() {
        invalidation_rejects_queued_segments_and_late_asr_before_dispatch(SpeechControl::Reset)
            .await;
    }

    #[tokio::test]
    async fn ptt_press_rejects_queued_segments_and_late_asr_before_dispatch() {
        invalidation_rejects_queued_segments_and_late_asr_before_dispatch(
            SpeechControl::PushToTalk(true),
        )
        .await;
    }

    struct DropFlag(Arc<AtomicBool>);

    impl Drop for DropFlag {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    struct HangingAsr(Arc<AtomicBool>);

    impl SpeechTranscriber for HangingAsr {
        fn transcribe<'a>(&'a self, _: &'a [u8]) -> SpeechFuture<'a, Transcript> {
            Box::pin(async move {
                let _guard = DropFlag(Arc::clone(&self.0));
                std::future::pending::<Result<Transcript, SpeechSessionError>>().await
            })
        }
    }

    #[tokio::test]
    async fn stalled_asr_cannot_hold_session_shutdown_open() {
        let released = Arc::new(AtomicBool::new(false));
        let delivered = Arc::new(Mutex::new(Vec::new()));
        let session = SpeechInputHandler::new(
            Arc::new(HangingAsr(Arc::clone(&released))),
            Arc::new(Chat(Arc::clone(&delivered))),
            Arc::new(SilentPlayback),
        );
        let config = SegmentConfig {
            mode: SpeechMode::Automatic,
            pre_roll_frames: 0,
            start_voice_frames: 2,
            end_silence_frames: 3,
            min_segment_frames: 2,
            max_segment_frames: 25,
        };
        let frames = [vec![[100; FRAME_SAMPLES]; 5], vec![[0; FRAME_SAMPLES]; 4]].concat();
        let (_controls_send, controls_receive) = mpsc::channel(2);
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            session.run_with_drain_timeout(
                Capture(frames),
                SpeechSegmenter::new(Gate, config).unwrap(),
                controls_receive,
                CancellationToken::new(),
                Duration::from_millis(40),
            ),
        )
        .await
        .expect("dispatch deadline should terminate the session");
        assert!(
            matches!(result, Err(SpeechSessionError::Task(message)) if message.contains("drain exceeded"))
        );
        tokio::time::timeout(Duration::from_secs(1), async {
            while !released.load(Ordering::Acquire) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("aborted ASR future should be dropped");
        assert!(delivered.lock().unwrap().is_empty());
    }
}
