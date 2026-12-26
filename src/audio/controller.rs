//! Application-owned microphone session coordination. The audio and ASR pipeline
//! remains in `SpeechInputHandler`; this component owns its task and controls.

use std::{path::PathBuf, sync::Arc};

use thiserror::Error;
use tokio::{
    sync::{mpsc, watch},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

use crate::settings::{AsrPreferences, SettingsSnapshot, SpeechModelReference, SpeechSettings};

use super::{
    device::{CaptureBackend, FfmpegCapture, FfplayOutput},
    segment::{SegmentConfig, SpeechMode, SpeechSegmenter},
    session::{AsrCaptureHealth, SpeechControl, SpeechInputHandler, SpeechSessionError},
    vad::{EarshotVad, VoiceThreshold},
};

const FRAME_MS: usize = 16;
const CAPTURE_LOG_TARGET: &str = "neuromita::diagnostics::capture";

fn failure_kind(error: &SpeechSessionError) -> &'static str {
    match error {
        SpeechSessionError::Audio(_) => "audio_device",
        SpeechSessionError::Segment(_) => "segment",
        SpeechSessionError::Asr(_) => "asr",
        SpeechSessionError::AsrTransport(_) => "asr_transport",
        SpeechSessionError::Conversation(_) => "conversation",
        SpeechSessionError::DispatchClosed => "dispatch_closed",
        SpeechSessionError::QueueFull => "queue_full",
        SpeechSessionError::Task(_) => "task",
    }
}

/// Display only trusted operation names and a normalized integer deadline, never
/// a freeform worker response or arbitrary text after a recognized prefix.
pub fn asr_timeout_details(error: &str) -> Option<(&'static str, u32)> {
    let (operation, deadline) = error
        .strip_prefix("ASR failed: native worker timed out during ")?
        .split_once(" after ")?;
    let operation = match operation {
        "infer" => "infer",
        "stream_start" => "stream_start",
        "stream_push" => "stream_push",
        "stream_finish" => "stream_finish",
        "stream_cancel" => "stream_cancel",
        _ => return None,
    };
    let deadline = deadline.strip_suffix('s')?;
    if deadline.is_empty() || deadline.len() > 5 || !deadline.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((operation, deadline.parse().ok()?))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeechSessionPhase {
    Stopped,
    Starting,
    Listening,
    Stopping,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeechSessionSnapshot {
    pub phase: SpeechSessionPhase,
    pub last_error: Option<String>,
}

impl Default for SpeechSessionSnapshot {
    fn default() -> Self {
        Self {
            phase: SpeechSessionPhase::Stopped,
            last_error: None,
        }
    }
}

/// Identity of one controller lifecycle, including the idle state from which a
/// command may start capture. Health messages do not advance this identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpeechSessionStamp {
    pub generation: uuid::Uuid,
    pub phase: SpeechSessionPhase,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SpeechSessionObservation {
    pub generation: uuid::Uuid,
    pub snapshot: SpeechSessionSnapshot,
    pub manual_hold: bool,
}

impl SpeechSessionObservation {
    pub fn stamp(&self) -> SpeechSessionStamp {
        SpeechSessionStamp {
            generation: self.generation,
            phase: self.snapshot.phase,
        }
    }
}

#[derive(Debug, Error)]
pub enum SpeechCaptureError {
    #[error("application speech capture owner stopped")]
    Stopped,
    #[error("speech session is already running")]
    AlreadyRunning,
    #[error("speech session is not running")]
    NotRunning,
    #[error("suspended speech session was invalidated by another stop or model change")]
    StaleSuspension,
    #[error("speech session identity conflict")]
    StaleSession,
    #[error("push-to-talk hold is unavailable or already owned")]
    HoldConflict,
    #[error("invalid speech capture configuration: {0}")]
    Invalid(String),
    #[error(transparent)]
    Session(#[from] SpeechSessionError),
    #[error("speech session task failed: {0}")]
    Task(String),
}

#[derive(Clone, PartialEq)]
pub(crate) struct CaptureInput {
    pub(crate) preferences: AsrPreferences,
    model: Option<SpeechModelReference>,
}

impl CaptureInput {
    pub(crate) fn new(speech: &SpeechSettings) -> Self {
        Self {
            preferences: speech.asr.clone(),
            model: speech.asr_model.clone(),
        }
    }

    pub(crate) fn matches(&self, snapshot: &SettingsSnapshot) -> bool {
        self.model == snapshot.values.speech.asr_model && self.same_input(snapshot)
    }

    pub(super) fn guard(
        self: Arc<Self>,
        settings: watch::Receiver<Arc<SettingsSnapshot>>,
    ) -> super::ticket::InputGuard {
        Arc::new(move || self.matches(&settings.borrow()))
    }

    fn same_input(&self, snapshot: &SettingsSnapshot) -> bool {
        let speech = &snapshot.values.speech;
        !snapshot.closed && speech.asr.enabled && self.preferences.same_capture_input(speech)
    }
}

pub(crate) trait AsrReadiness: Send + Sync {
    fn is_ready(&self, model_id: &str, revision: &str) -> bool;
}

struct CaptureGate {
    settings: watch::Receiver<Arc<SettingsSnapshot>>,
    asr: Box<dyn AsrReadiness>,
    ready: Option<CaptureInput>,
}

impl CaptureGate {
    fn accepts(&self, input: &CaptureInput, resuming: bool) -> bool {
        let settings = self.settings.borrow();
        let Some(ready) = &self.ready else {
            return false;
        };
        let Some(model) = &ready.model else {
            return false;
        };
        let Some(revision) = model.source_key() else {
            return false;
        };
        ready.matches(&settings)
            && input.same_input(&settings)
            && (resuming || input.model == ready.model)
            && self.asr.is_ready(&model.model_id, revision)
    }
}

#[derive(Clone)]
pub struct SpeechCaptureConfig {
    input: Option<Arc<CaptureInput>>,
    pub native_host: Option<String>,
    pub ffmpeg: PathBuf,
    pub ffplay: PathBuf,
    pub backend: CaptureBackend,
    pub device: String,
    pub threshold: VoiceThreshold,
    segment: SegmentConfig<CaptureMode>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CaptureMode {
    Continuous,
    Radio,
    PushToTalk,
    GameContinuous,
    GameHold,
}

impl CaptureMode {
    pub fn configured(id: &str) -> Option<Self> {
        match id {
            "continuous" => Some(Self::Continuous),
            "radio" => Some(Self::Radio),
            "push_to_talk" => Some(Self::PushToTalk),
            _ => None,
        }
    }

    pub(super) fn validate_hold(self, hold: Option<uuid::Uuid>) -> Result<(), SpeechCaptureError> {
        self.initial_hold(hold).map(|_| ())
    }

    fn segmentation(self) -> SpeechMode {
        match self {
            Self::Continuous | Self::GameContinuous => SpeechMode::Automatic,
            Self::Radio | Self::PushToTalk | Self::GameHold => SpeechMode::PushToTalk,
        }
    }

    pub fn game_owned(self) -> bool {
        matches!(self, Self::GameContinuous | Self::GameHold)
    }

    fn initial_hold(self, hold: Option<uuid::Uuid>) -> Result<HoldOwner, SpeechCaptureError> {
        match (self, hold) {
            (Self::Radio, None) => Ok(HoldOwner::Unscoped),
            (Self::PushToTalk | Self::GameHold, Some(id)) => Ok(HoldOwner::Scoped(id)),
            (Self::PushToTalk | Self::Continuous | Self::GameContinuous, None) => {
                Ok(HoldOwner::Released)
            }
            _ => Err(SpeechCaptureError::HoldConflict),
        }
    }
}

impl SpeechCaptureConfig {
    pub(crate) fn bind_input(mut self, input: CaptureInput) -> Result<Self, SpeechCaptureError> {
        let preferences = &input.preferences;
        let current =
            Self::from_preferences(preferences, self.ffmpeg.clone(), self.ffplay.clone())?;
        if self.device != current.device
            || self.backend != current.backend
            || self.native_host != current.native_host
            || self.threshold != current.threshold
            || self.segment != current.segment
        {
            return Err(SpeechCaptureError::StaleSession);
        }
        self.input = Some(Arc::new(input));
        Ok(self)
    }

    pub fn mode(&self) -> CaptureMode {
        self.segment.mode
    }

    pub fn segment_config(&self) -> SegmentConfig {
        self.segment.map_mode(CaptureMode::segmentation)
    }

    pub(crate) fn with_voice_activity(mut self) -> Self {
        self.segment.mode = CaptureMode::Continuous;
        self
    }

    pub(crate) fn with_game_voice_activity(mut self) -> Self {
        self.segment.mode = CaptureMode::GameContinuous;
        self
    }

    pub(crate) fn with_one_shot_hold(mut self) -> Self {
        self.segment.mode = CaptureMode::GameHold;
        self
    }

    pub fn from_preferences(
        preferences: &AsrPreferences,
        ffmpeg: PathBuf,
        ffplay: PathBuf,
    ) -> Result<Self, SpeechCaptureError> {
        let backend = CaptureBackend::from_name(&preferences.audio_backend)
            .map_err(|error| SpeechCaptureError::Invalid(error.to_string()))?;
        let mode = CaptureMode::configured(&preferences.input_mode).ok_or_else(|| {
            SpeechCaptureError::Invalid(format!(
                "unsupported input mode: {}",
                preferences.input_mode
            ))
        })?;
        if backend != CaptureBackend::Native
            && (!ffmpeg.is_absolute()
                || !ffplay.is_absolute()
                || !ffmpeg.is_file()
                || !ffplay.is_file())
        {
            return Err(SpeechCaptureError::Invalid(
                "explicit FFmpeg and FFplay binaries are required".into(),
            ));
        }
        if preferences.device_id.is_empty()
            || preferences.device_id.len() > 512
            || preferences.device_id.contains('\0')
        {
            return Err(SpeechCaptureError::Invalid(
                "explicit audio input identity required".into(),
            ));
        }
        let threshold = VoiceThreshold::new(f32::from(preferences.vad_threshold_milli) / 1000.0)
            .map_err(|error| SpeechCaptureError::Invalid(error.to_string()))?;
        let frames = |ms: u32| -> usize { (ms as usize).div_ceil(FRAME_MS) };
        let max_frames = frames(preferences.max_speech_ms);
        let min_frames = frames(preferences.min_speech_ms).max(1);
        let segment = SegmentConfig {
            mode,
            pre_roll_frames: frames(preferences.pre_buffer_ms),
            start_voice_frames: 3,
            end_silence_frames: frames(preferences.silence_ms).max(1),
            min_segment_frames: min_frames,
            max_segment_frames: max_frames,
        };
        if segment.min_segment_frames > segment.max_segment_frames
            || segment.pre_roll_frames > segment.max_segment_frames
            || preferences.chunk_size == 0
        {
            return Err(SpeechCaptureError::Invalid(
                "incompatible segmentation limits".into(),
            ));
        }
        Ok(Self {
            input: None,
            native_host: (backend == CaptureBackend::Native)
                .then(|| preferences.audio_backend.clone()),
            ffmpeg,
            ffplay,
            backend,
            device: preferences.device_id.clone(),
            threshold,
            segment,
        })
    }
}

struct ActiveSession {
    restart: CaptureRequest,
    stop: CancellationToken,
    control: mpsc::Sender<SpeechControl>,
    task: JoinHandle<()>,
    hold: HoldOwner,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum HoldOwner {
    Released,
    Unscoped,
    Scoped(uuid::Uuid),
}

type CaptureFactory = dyn Fn(&SpeechCaptureConfig) -> Result<Box<dyn super::device::AudioCapture>, SpeechSessionError>
    + Send
    + Sync;

#[derive(Clone)]
struct CaptureRequest {
    handler: SpeechInputHandler,
    stop: CancellationToken,
    config: SpeechCaptureConfig,
    open: Arc<CaptureFactory>,
}

#[derive(Clone)]
pub struct SuspendedCapture {
    epoch: uuid::Uuid,
    request: CaptureRequest,
    hold: Arc<HoldOwner>,
}

#[derive(Clone, Copy)]
pub(crate) enum CapturePause {
    MicrophoneTest,
    Reconfiguration,
}

#[derive(Default)]
struct CapturePauses {
    testing: bool,
    reconfiguring: bool,
    pending: Option<SuspendedCapture>,
}

impl CapturePauses {
    fn flag(&mut self, reason: CapturePause) -> &mut bool {
        match reason {
            CapturePause::MicrophoneTest => &mut self.testing,
            CapturePause::Reconfiguration => &mut self.reconfiguring,
        }
    }
}

pub struct SpeechSessionController {
    gate: Option<CaptureGate>,
    pauses: CapturePauses,
    epoch: uuid::Uuid,
    sender: watch::Sender<SpeechSessionObservation>,
    active: Option<ActiveSession>,
    suspended_hold: std::sync::Weak<HoldOwner>,
}

impl Default for SpeechSessionController {
    fn default() -> Self {
        Self::new(None)
    }
}

impl SpeechSessionController {
    fn new(gate: Option<CaptureGate>) -> Self {
        let epoch = uuid::Uuid::new_v4();
        let (sender, _) = watch::channel(SpeechSessionObservation {
            generation: epoch,
            ..Default::default()
        });
        Self {
            gate,
            epoch,
            sender,
            active: None,
            suspended_hold: Default::default(),
            pauses: CapturePauses::default(),
        }
    }
}

fn report_capture_health(
    sender: &watch::Sender<SpeechSessionObservation>,
    capture_session_id: uuid::Uuid,
    run_stop: &CancellationToken,
    health: AsrCaptureHealth,
) {
    if run_stop.is_cancelled() {
        return;
    }
    tracing::info!(target: CAPTURE_LOG_TARGET, %capture_session_id, ?health, "ASR stream health changed");
    let unavailable = matches!(health, AsrCaptureHealth::Unavailable);
    let last_error = match health {
        AsrCaptureHealth::Recovering => Some("ASR recovering; recording remains open".to_owned()),
        AsrCaptureHealth::Healthy => None,
        AsrCaptureHealth::Unavailable => {
            run_stop.cancel();
            Some("ASR unavailable; reinitialize before another recording".to_owned())
        }
    };
    sender.send_if_modified(|observation| {
        if observation.generation != capture_session_id
            || observation.snapshot.phase != SpeechSessionPhase::Listening
        {
            return false;
        }
        if unavailable {
            observation.manual_hold = false;
            observation.snapshot.phase = SpeechSessionPhase::Failed;
        }
        observation.snapshot.last_error = last_error;
        true
    });
}

impl SpeechSessionController {
    pub(crate) fn with_sources(
        settings: watch::Receiver<Arc<SettingsSnapshot>>,
        asr: impl AsrReadiness + 'static,
    ) -> Self {
        Self::new(Some(CaptureGate {
            settings,
            asr: Box::new(asr),
            ready: None,
        }))
    }

    pub(crate) fn reconciled_input(&mut self, speech: &SpeechSettings) {
        if let Some(gate) = &mut self.gate {
            gate.ready = Some(CaptureInput::new(speech));
        }
    }

    fn validate_start(
        &self,
        config: &SpeechCaptureConfig,
        resuming: bool,
    ) -> Result<(), SpeechCaptureError> {
        if self.pauses.testing {
            return Err(SpeechCaptureError::AlreadyRunning);
        }
        self.validate_input(config, resuming)
    }

    pub(crate) fn validate_request(
        &self,
        config: &SpeechCaptureConfig,
    ) -> Result<(), SpeechCaptureError> {
        self.validate_input(config, false)
    }

    pub(crate) fn game_owned(&self) -> bool {
        self.active.as_ref().is_some_and(|active| {
            !active.task.is_finished() && active.restart.config.mode().game_owned()
        })
    }

    fn validate_input(
        &self,
        config: &SpeechCaptureConfig,
        resuming: bool,
    ) -> Result<(), SpeechCaptureError> {
        if self.pauses.reconfiguring {
            return Err(SpeechCaptureError::AlreadyRunning);
        }
        if let Some(gate) = &self.gate
            && !config
                .input
                .as_ref()
                .is_some_and(|input| gate.accepts(input, resuming))
        {
            return Err(SpeechCaptureError::StaleSession);
        }
        Ok(())
    }

    pub fn observe(&self) -> watch::Receiver<SpeechSessionObservation> {
        self.sender.subscribe()
    }

    pub fn snapshot(&self) -> SpeechSessionSnapshot {
        self.sender.borrow().snapshot.clone()
    }

    pub fn observation(&self) -> SpeechSessionObservation {
        self.sender.borrow().clone()
    }

    fn publish(&self, snapshot: SpeechSessionSnapshot) {
        self.sender.send_replace(SpeechSessionObservation {
            generation: self.epoch,
            snapshot,
            manual_hold: false,
        });
    }

    pub(crate) async fn require_stamp(
        &mut self,
        expected: SpeechSessionStamp,
    ) -> Result<(), SpeechCaptureError> {
        self.reap().await;
        if self.observation().stamp() != expected {
            return Err(SpeechCaptureError::StaleSession);
        }
        Ok(())
    }

    pub async fn start(
        &mut self,
        handler: SpeechInputHandler,
        stop: CancellationToken,
        config: SpeechCaptureConfig,
    ) -> Result<(), SpeechCaptureError> {
        self.start_with_hold(handler, stop, config, None).await
    }

    pub(crate) async fn start_with_hold(
        &mut self,
        handler: SpeechInputHandler,
        stop: CancellationToken,
        config: SpeechCaptureConfig,
        hold: Option<uuid::Uuid>,
    ) -> Result<(), SpeechCaptureError> {
        self.start_with(handler, stop, config, hold, |config| {
            if let Some(host) = &config.native_host {
                Ok(Box::new(super::native::NativeCapture::start(
                    host,
                    &config.device,
                )?))
            } else {
                Ok(Box::new(FfmpegCapture::start(
                    config.ffmpeg.clone(),
                    config.backend,
                    &config.device,
                )?))
            }
        })
        .await
    }

    async fn start_with(
        &mut self,
        handler: SpeechInputHandler,
        stop: CancellationToken,
        config: SpeechCaptureConfig,
        hold: Option<uuid::Uuid>,
        setup_capture: impl Fn(
            &SpeechCaptureConfig,
        )
            -> Result<Box<dyn super::device::AudioCapture>, SpeechSessionError>
        + Send
        + Sync
        + 'static,
    ) -> Result<(), SpeechCaptureError> {
        self.reap().await;
        if self.active.is_some() {
            return Err(SpeechCaptureError::AlreadyRunning);
        }
        let initial_hold = config.mode().initial_hold(hold)?;
        self.start_session(
            CaptureRequest {
                handler,
                stop,
                config,
                open: Arc::new(setup_capture),
            },
            initial_hold,
            false,
        )
    }

    fn start_session(
        &mut self,
        mut restart: CaptureRequest,
        initial_hold: HoldOwner,
        resuming: bool,
    ) -> Result<(), SpeechCaptureError> {
        self.validate_start(&restart.config, resuming)?;
        if resuming && let Some(gate) = &self.gate {
            restart.config.input = gate.ready.clone().map(Arc::new);
        }
        if restart.stop.is_cancelled() {
            return Err(SpeechCaptureError::Invalid(
                "application is shutting down".into(),
            ));
        }
        let config = &restart.config;
        let mode = config.mode();
        self.pauses.pending = None;
        self.suspended_hold = Default::default();
        self.epoch = uuid::Uuid::new_v4();
        self.publish(SpeechSessionSnapshot {
            phase: SpeechSessionPhase::Starting,
            last_error: None,
        });
        let capture_session_id = self.epoch;
        let native_capture = config.native_host.is_some();
        let started = std::time::Instant::now();
        let setup = (|| {
            let capture = (restart.open)(config)?;
            let segmenter =
                SpeechSegmenter::new(EarshotVad::new(config.threshold), config.segment_config())?;
            Ok::<_, SpeechSessionError>((capture, segmenter))
        })();
        let (capture, segmenter) = match setup {
            Ok(value) => value,
            Err(error) => {
                tracing::warn!(target: CAPTURE_LOG_TARGET, %capture_session_id,
                    ?mode, native_capture, kind = failure_kind(&error), "capture setup failed");
                self.publish(SpeechSessionSnapshot {
                    phase: SpeechSessionPhase::Failed,
                    last_error: Some(error.to_string()),
                });
                return Err(error.into());
            }
        };
        let (control, receive) = mpsc::channel(8);
        if let Err(error) = self.validate_start(config, false) {
            self.publish(SpeechSessionSnapshot::default());
            return Err(error);
        }
        if restart.stop.is_cancelled() {
            self.publish(SpeechSessionSnapshot::default());
            return Err(SpeechCaptureError::Stopped);
        }
        if initial_hold != HoldOwner::Released {
            control
                .try_send(SpeechControl::PushToTalk(true))
                .map_err(|error| SpeechCaptureError::Invalid(error.to_string()))?;
        }
        self.sender.send_replace(SpeechSessionObservation {
            generation: self.epoch,
            snapshot: SpeechSessionSnapshot {
                phase: SpeechSessionPhase::Listening,
                last_error: None,
            },
            manual_hold: mode == CaptureMode::PushToTalk,
        });
        let sender = self.sender.clone();
        let handler = restart.handler.clone();
        let handler = match (&self.gate, &config.input) {
            (Some(gate), Some(input)) => {
                handler.with_input(input.clone().guard(gate.settings.clone()))
            }
            _ => handler,
        };
        let run_stop = restart.stop.child_token();
        let session_stop = run_stop.clone();
        tracing::info!(target: CAPTURE_LOG_TARGET, %capture_session_id, ?mode, native_capture, "capture listening");
        let span =
            tracing::info_span!(target: CAPTURE_LOG_TARGET, "capture_session", %capture_session_id);
        use tracing::Instrument as _;
        let task = tokio::spawn(async move {
            let result = handler
                .run_with_health(capture, segmenter, receive, run_stop.child_token(),
                    std::time::Duration::from_secs(30), |health| {
                        report_capture_health(&sender, capture_session_id, &run_stop, health);
                    })
                .await;
            let elapsed_ms = started.elapsed().as_millis() as u64;
            match &result {
                Err(error) if !run_stop.is_cancelled() => tracing::warn!(target: CAPTURE_LOG_TARGET,
                    %capture_session_id, elapsed_ms, kind = failure_kind(error), "capture session failed"),
                _ => tracing::info!(target: CAPTURE_LOG_TARGET, %capture_session_id,
                    elapsed_ms, cancelled = run_stop.is_cancelled(), "capture session finished"),
            }
            sender.send_if_modified(|observation| {
                if observation.generation != capture_session_id || observation.snapshot.phase == SpeechSessionPhase::Failed { return false; }
                observation.manual_hold = false;
                observation.snapshot = match result {
                    Ok(()) => SpeechSessionSnapshot::default(),
                    Err(_error) if run_stop.is_cancelled() => SpeechSessionSnapshot::default(),
                    Err(error) => SpeechSessionSnapshot { phase: SpeechSessionPhase::Failed, last_error: Some(error.to_string()) },
                };
                true
            });
        }.instrument(span));
        self.active = Some(ActiveSession {
            restart,
            stop: session_stop,
            control,
            task,
            hold: initial_hold,
        });
        Ok(())
    }

    fn active_input_current(&self) -> bool {
        self.gate.as_ref().is_none_or(|gate| {
            self.active
                .as_ref()
                .and_then(|active| active.restart.config.input.as_ref())
                .is_some_and(|input| input.matches(&gate.settings.borrow()))
        })
    }

    pub async fn press(&mut self, pressed: bool) -> Result<(), SpeechCaptureError> {
        self.reap().await;
        if !pressed && let Some(hold) = self.suspended_hold.upgrade() {
            if *hold != HoldOwner::Unscoped {
                return Err(SpeechCaptureError::HoldConflict);
            }
            self.stop().await;
            return Ok(());
        }
        let active = self.active.as_ref().ok_or(SpeechCaptureError::NotRunning)?;
        if !matches!(
            active.restart.config.mode(),
            CaptureMode::PushToTalk | CaptureMode::Radio
        ) || matches!(active.hold, HoldOwner::Scoped(_))
        {
            return Err(SpeechCaptureError::HoldConflict);
        }
        if !self.active_input_current() {
            if !pressed {
                self.stop().await;
            }
            return Err(SpeechCaptureError::StaleSession);
        }
        let active = self.active.as_mut().ok_or(SpeechCaptureError::NotRunning)?;
        active
            .control
            .send(SpeechControl::PushToTalk(pressed))
            .await
            .map_err(|_| SpeechCaptureError::NotRunning)?;
        active.hold = if pressed {
            HoldOwner::Unscoped
        } else {
            HoldOwner::Released
        };
        Ok(())
    }

    pub(crate) async fn begin_hold(
        &mut self,
        expected: SpeechSessionStamp,
        hold: uuid::Uuid,
    ) -> Result<(), SpeechCaptureError> {
        self.require_stamp(expected).await?;
        if expected.phase != SpeechSessionPhase::Listening {
            return Err(SpeechCaptureError::HoldConflict);
        }
        if !self.active_input_current() {
            return Err(SpeechCaptureError::StaleSession);
        }
        let active = self.active.as_mut().ok_or(SpeechCaptureError::NotRunning)?;
        if active.restart.config.mode() != CaptureMode::PushToTalk {
            return Err(SpeechCaptureError::HoldConflict);
        }
        if active.hold == HoldOwner::Scoped(hold) {
            return Ok(());
        }
        if active.hold != HoldOwner::Released {
            return Err(SpeechCaptureError::HoldConflict);
        }
        active
            .control
            .send(SpeechControl::PushToTalk(true))
            .await
            .map_err(|_| SpeechCaptureError::NotRunning)?;
        active.hold = HoldOwner::Scoped(hold);
        Ok(())
    }

    pub(crate) async fn end_hold(&mut self, hold: uuid::Uuid) {
        self.reap().await;
        if self.suspended_hold.upgrade().as_deref() == Some(&HoldOwner::Scoped(hold)) {
            self.stop().await;
            return;
        }
        let current = self.active_input_current();
        if let Some(active) = self.active.as_mut().filter(|active| {
            active.hold == HoldOwner::Scoped(hold)
                && active.restart.config.mode() == CaptureMode::PushToTalk
        }) {
            if !current {
                self.stop().await;
                return;
            }
            active.hold = HoldOwner::Released;
            let _ = active.control.send(SpeechControl::PushToTalk(false)).await;
        }
    }

    pub(crate) async fn finish_hold(&mut self, hold: uuid::Uuid) -> Result<(), SpeechCaptureError> {
        self.reap().await;
        let current = self.active_input_current();
        let active = self
            .active
            .as_mut()
            .filter(|active| {
                active.hold == HoldOwner::Scoped(hold)
                    && active.restart.config.mode() == CaptureMode::GameHold
            })
            .ok_or(SpeechCaptureError::HoldConflict)?;
        if !current {
            self.stop().await;
            return Err(SpeechCaptureError::StaleSession);
        }
        active
            .control
            .send(SpeechControl::FinishHold)
            .await
            .map_err(|_| SpeechCaptureError::NotRunning)?;
        active.hold = HoldOwner::Released;
        self.sender.send_if_modified(|observation| {
            if observation.snapshot.phase != SpeechSessionPhase::Listening {
                return false;
            }
            observation.snapshot.phase = SpeechSessionPhase::Stopping;
            true
        });
        Ok(())
    }

    pub(crate) fn testing_microphone(&self) -> bool {
        self.pauses.testing
    }

    #[cfg(test)]
    pub(crate) fn has_pending_capture(&self) -> bool {
        self.pauses.pending.is_some()
    }

    pub(crate) async fn pause_capture(&mut self, reason: CapturePause) {
        if self.pauses.pending.is_none() {
            let pending = self.suspend().await;
            if pending.is_none() && matches!(reason, CapturePause::Reconfiguration) {
                self.stop().await;
            }
            self.pauses.pending = pending;
        }
        *self.pauses.flag(reason) = true;
    }

    pub(crate) async fn finish_pause(
        &mut self,
        reason: CapturePause,
        restore: bool,
    ) -> Result<(), SpeechCaptureError> {
        if !std::mem::take(self.pauses.flag(reason)) {
            return Ok(());
        }
        if !restore {
            self.pauses.pending = None;
        }
        if self.pauses.testing || self.pauses.reconfiguring {
            return Ok(());
        }
        if let Some(gate) = &self.gate
            && let Some(session) = &self.pauses.pending
        {
            let current = gate.settings.borrow();
            if !session
                .request
                .config
                .input
                .as_ref()
                .is_some_and(|input| input.same_input(&current))
            {
                self.pauses.pending = None;
            } else if !gate
                .ready
                .as_ref()
                .is_some_and(|ready| ready.matches(&current))
            {
                // A model change was published before its watcher acquired the controller.
                self.pauses.reconfiguring = true;
                return Ok(());
            }
        }
        if let Some(session) = self.pauses.pending.take() {
            self.resume(session).await?;
        }
        Ok(())
    }

    pub async fn suspend(&mut self) -> Option<SuspendedCapture> {
        self.reap().await;
        let active = self.active.as_ref()?;
        let mode = active.restart.config.mode();
        let resumable = !mode.game_owned()
            && (mode != CaptureMode::Radio || active.hold != HoldOwner::Released)
            && !active.stop.is_cancelled()
            && self.snapshot().phase == SpeechSessionPhase::Listening;
        let restart = resumable.then(|| (active.restart.clone(), active.hold));
        self.stop().await;
        let (request, hold) = restart?;
        let hold = Arc::new(hold);
        // Keep releases effective only while the matching suspension still exists.
        self.suspended_hold = Arc::downgrade(&hold);
        Some(SuspendedCapture {
            epoch: self.epoch,
            request,
            hold,
        })
    }

    pub async fn resume(&mut self, suspended: SuspendedCapture) -> Result<(), SpeechCaptureError> {
        if suspended.epoch != self.epoch {
            return Err(SpeechCaptureError::StaleSuspension);
        }
        self.start_session(suspended.request, *suspended.hold, true)
    }

    pub(crate) async fn stop_if_active(&mut self) {
        if self.suspended_hold.upgrade().is_some()
            || matches!(
                self.snapshot().phase,
                SpeechSessionPhase::Listening
                    | SpeechSessionPhase::Starting
                    | SpeechSessionPhase::Stopping
            )
        {
            self.stop().await;
        }
    }

    pub async fn stop(&mut self) {
        self.pauses.pending = None;
        self.suspended_hold = Default::default();
        self.epoch = uuid::Uuid::new_v4();
        if let Some(active) = self.active.take() {
            self.publish(SpeechSessionSnapshot {
                phase: SpeechSessionPhase::Stopping,
                last_error: None,
            });
            active.stop.cancel();
            if let Err(error) = active.task.await {
                tracing::warn!(target: CAPTURE_LOG_TARGET, panicked = error.is_panic(),
                    cancelled = error.is_cancelled(), "capture task join failed while stopping");
            }
            self.publish(SpeechSessionSnapshot::default());
        } else {
            self.publish(self.snapshot());
        }
    }

    async fn reap(&mut self) {
        if self
            .active
            .as_ref()
            .is_some_and(|active| active.task.is_finished())
            && let Some(active) = self.active.take()
            && let Err(error) = active.task.await
        {
            tracing::warn!(target: CAPTURE_LOG_TARGET, panicked = error.is_panic(),
                cancelled = error.is_cancelled(), "capture task join failed while reaping");
            self.publish(SpeechSessionSnapshot {
                phase: SpeechSessionPhase::Failed,
                last_error: Some("speech task failed".to_owned()),
            });
        }
    }
}

impl Drop for SpeechSessionController {
    fn drop(&mut self) {
        if let Some(active) = self.active.take() {
            active.stop.cancel();
            active.task.abort();
        }
    }
}

pub fn playback(config: &SpeechCaptureConfig) -> Arc<dyn super::device::AudioPlayback> {
    if config.native_host.is_some() {
        return Arc::new(super::monitor::NativePlayback);
    }
    Arc::new(FfplayOutput {
        binary: config.ffplay.clone(),
    })
}

#[cfg(test)]
pub(crate) use tests::{fixture_config_with_mode, fixture_settings, start_fixture_with_config};

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn session_begins_stopped_and_rejects_ptt_without_capture() {
        let mut owner = SpeechSessionController::default();
        assert_eq!(owner.snapshot().phase, SpeechSessionPhase::Stopped);
        assert!(matches!(
            owner.press(true).await,
            Err(SpeechCaptureError::NotRunning)
        ));
        owner.stop().await;
        assert_eq!(owner.snapshot().phase, SpeechSessionPhase::Stopped);
    }

    struct FixtureCapture(
        Arc<tokio::sync::Mutex<mpsc::Receiver<super::super::device::DeviceError>>>,
    );
    impl super::super::device::AudioCapture for FixtureCapture {
        fn next_frame(
            &mut self,
        ) -> super::super::device::DeviceFuture<'_, Option<super::super::vad::MonoPcm16Frame>>
        {
            Box::pin(async {
                match self.0.lock().await.recv().await {
                    Some(error) => Err(error),
                    None => Ok(None),
                }
            })
        }
    }

    struct UnusedSpeech;
    impl super::super::session::SpeechTranscriber for UnusedSpeech {
        fn transcribe<'a>(
            &'a self,
            _: &'a [u8],
        ) -> super::super::session::SpeechFuture<'a, crate::ai_contract::speech::Transcript>
        {
            panic!("fixture supplies no PCM")
        }
    }
    impl super::super::session::SpeechConversation for UnusedSpeech {
        fn reply<'a>(
            &'a self,
            _: &'a super::super::ticket::SpeechTicket,
            _: &'a crate::ai_contract::speech::Transcript,
        ) -> super::super::session::SpeechFuture<'a, Option<crate::voice::AudioArtifact>> {
            panic!("fixture supplies no PCM")
        }
    }

    fn fixture_handler() -> SpeechInputHandler {
        SpeechInputHandler::new(
            Arc::new(UnusedSpeech),
            Arc::new(UnusedSpeech),
            Arc::new(super::super::device::SilentPlayback),
        )
    }

    #[test]
    fn capture_mode_controls_initial_hold_segmentation_and_ownership() {
        let id = uuid::Uuid::new_v4();
        for (mode, segment, game, unheld, held) in [
            (
                CaptureMode::Continuous,
                SpeechMode::Automatic,
                false,
                Some(HoldOwner::Released),
                None,
            ),
            (
                CaptureMode::GameContinuous,
                SpeechMode::Automatic,
                true,
                Some(HoldOwner::Released),
                None,
            ),
            (
                CaptureMode::Radio,
                SpeechMode::PushToTalk,
                false,
                Some(HoldOwner::Unscoped),
                None,
            ),
            (
                CaptureMode::PushToTalk,
                SpeechMode::PushToTalk,
                false,
                Some(HoldOwner::Released),
                Some(HoldOwner::Scoped(id)),
            ),
            (
                CaptureMode::GameHold,
                SpeechMode::PushToTalk,
                true,
                None,
                Some(HoldOwner::Scoped(id)),
            ),
        ] {
            assert_eq!(mode.segmentation(), segment);
            assert_eq!(mode.game_owned(), game);
            assert_eq!(mode.initial_hold(None).ok(), unheld);
            assert_eq!(mode.initial_hold(Some(id)).ok(), held);
        }
        let config = fixture_config().with_one_shot_hold().with_voice_activity();
        assert_eq!(config.mode(), CaptureMode::Continuous);
        assert!(config.mode().initial_hold(None).is_ok());
        assert!(!config.mode().game_owned());
    }

    pub(crate) fn fixture_settings() -> Arc<SettingsSnapshot> {
        use crate::settings::{AppSettings, PersistenceState};
        let mut values = AppSettings::initial_profile();
        values.speech.asr.enabled = true;
        values.speech.asr.audio_backend = "pulse".into();
        values.speech.asr.device_id = "fixture".into();
        values.speech.asr.input_mode = "continuous".into();
        values.speech.asr_model = Some(SpeechModelReference::rust("first", "a".repeat(64)));
        Arc::new(SettingsSnapshot {
            values,
            closed: false,
            revision: 1,
            persisted_revision: None,
            persistence: PersistenceState::Pending,
        })
    }

    impl AsrReadiness for watch::Receiver<SpeechModelReference> {
        fn is_ready(&self, model_id: &str, revision: &str) -> bool {
            let active = self.borrow();
            active.model_id == model_id && active.source_key() == Some(revision)
        }
    }

    fn ready_runtime(model: &str, revision: char) -> SpeechModelReference {
        SpeechModelReference::rust(model, revision.to_string().repeat(64))
    }

    fn bound_config(settings: &SettingsSnapshot) -> SpeechCaptureConfig {
        fixture_config_with_mode("continuous")
            .bind_input(CaptureInput::new(&settings.values.speech))
            .unwrap()
    }

    #[tokio::test]
    async fn capture_admission_monitor_release_before_input_reconciliation_discards_restart() {
        let changes: [fn(&mut SettingsSnapshot); 5] = [
            |s| s.values.speech.asr.device_id = "other".into(),
            |s| s.values.speech.asr.audio_backend = "alsa".into(),
            |s| s.values.speech.asr.enabled = false,
            |s| {
                s.values
                    .speech
                    .asr
                    .model_languages
                    .insert("first".into(), "ru".into());
            },
            |s| s.closed = true,
        ];
        for change in changes {
            let initial = fixture_settings();
            let (settings, updates) = watch::channel(initial.clone());
            let (_runtime, status) = watch::channel(ready_runtime("first", 'a'));
            let mut owner = SpeechSessionController::with_sources(updates, status);
            owner.reconciled_input(&initial.values.speech);
            let _send = start_fixture_with_config(&mut owner, None, bound_config(&initial)).await;
            owner.pause_capture(CapturePause::MicrophoneTest).await;
            let paused = owner.observation();
            settings.send_modify(|current| change(Arc::make_mut(current)));
            owner
                .finish_pause(CapturePause::MicrophoneTest, true)
                .await
                .unwrap();
            assert_eq!(owner.observation(), paused);
            assert!(!owner.has_pending_capture());
        }
    }

    #[tokio::test]
    async fn capture_admission_monitor_release_waits_for_selected_model() {
        let initial = fixture_settings();
        let (settings, updates) = watch::channel(initial.clone());
        let (runtime, status) = watch::channel(ready_runtime("first", 'a'));
        let mut owner = SpeechSessionController::with_sources(updates, status);
        owner.reconciled_input(&initial.values.speech);
        let _send = start_fixture_with_config(&mut owner, None, bound_config(&initial)).await;
        owner.pause_capture(CapturePause::MicrophoneTest).await;
        settings.send_modify(|current| {
            Arc::make_mut(current).values.speech.asr_model =
                Some(SpeechModelReference::rust("second", "b".repeat(64)));
        });
        owner
            .finish_pause(CapturePause::MicrophoneTest, true)
            .await
            .unwrap();
        assert_eq!(owner.snapshot().phase, SpeechSessionPhase::Stopped);
        assert!(owner.has_pending_capture());
        owner.pause_capture(CapturePause::Reconfiguration).await;
        runtime.send_replace(ready_runtime("second", 'b'));
        owner.reconciled_input(&settings.borrow().values.speech);
        owner
            .finish_pause(CapturePause::Reconfiguration, true)
            .await
            .unwrap();
        assert_eq!(owner.snapshot().phase, SpeechSessionPhase::Listening);
        assert!(owner.active_input_current());
        owner.stop().await;
    }

    #[tokio::test]
    async fn capture_admission_rejects_stale_requests_before_open() {
        let initial = fixture_settings();
        let (settings, updates) = watch::channel(initial.clone());
        let (runtime, status) = watch::channel(ready_runtime("first", 'a'));
        let mut owner = SpeechSessionController::with_sources(updates, status);
        owner.reconciled_input(&initial.values.speech);
        let original = bound_config(&initial);
        async fn assert_rejected(
            owner: &mut SpeechSessionController,
            config: &SpeechCaptureConfig,
        ) {
            let before = owner.observation();
            let result = owner
                .start_with(
                    fixture_handler(),
                    CancellationToken::new(),
                    config.clone(),
                    None,
                    |_| panic!("stale request opened microphone"),
                )
                .await;
            assert!(matches!(
                result,
                Err(SpeechCaptureError::StaleSession | SpeechCaptureError::AlreadyRunning)
            ));
            assert_eq!(owner.observation(), before);
        }

        settings.send_modify(|s| Arc::make_mut(s).values.speech.asr.device_id = "other".into());
        assert_rejected(&mut owner, &original).await;
        settings.send_replace(initial.clone());
        runtime.send_replace(ready_runtime("other", 'a'));
        assert_rejected(&mut owner, &original).await;
        runtime.send_replace(ready_runtime("first", 'b'));
        assert_rejected(&mut owner, &original).await;
        runtime.send_replace(ready_runtime("first", 'a'));
        owner.pause_capture(CapturePause::Reconfiguration).await;
        assert_rejected(&mut owner, &original).await;
        owner
            .finish_pause(CapturePause::Reconfiguration, false)
            .await
            .unwrap();

        settings.send_modify(|s| {
            Arc::make_mut(s).values.speech.asr_model =
                Some(SpeechModelReference::rust("second", "b".repeat(64)))
        });
        runtime.send_replace(ready_runtime("second", 'b'));
        let next = bound_config(&settings.borrow());
        assert_rejected(&mut owner, &next).await;
        owner.reconciled_input(&settings.borrow().values.speech);
        assert_rejected(&mut owner, &original).await;
        settings.send_modify(|s| {
            let asr = &mut Arc::make_mut(s).values.speech.asr;
            asr.instant_send = !asr.instant_send;
        });
        let _send = start_fixture_with_config(&mut owner, None, next).await;
        owner.stop().await;
    }

    #[tokio::test]
    async fn capture_admission_rechecks_selection_during_device_open() {
        let initial = fixture_settings();
        let (settings, updates) = watch::channel(initial.clone());
        let (_runtime, status) = watch::channel(ready_runtime("first", 'a'));
        let mut owner = SpeechSessionController::with_sources(updates, status);
        owner.reconciled_input(&initial.values.speech);
        let result = owner
            .start_with(
                fixture_handler(),
                CancellationToken::new(),
                bound_config(&initial),
                None,
                move |_| {
                    settings.send_modify(|s| {
                        Arc::make_mut(s).values.speech.asr.device_id = "other".into()
                    });
                    Ok(Box::new(FixtureCapture(Arc::new(tokio::sync::Mutex::new(
                        mpsc::channel(1).1,
                    )))))
                },
            )
            .await;
        assert!(matches!(result, Err(SpeechCaptureError::StaleSession)));
        assert_eq!(owner.snapshot().phase, SpeechSessionPhase::Stopped);
        assert!(owner.active.is_none());
    }

    fn fixture_config() -> SpeechCaptureConfig {
        fixture_config_with_mode("push_to_talk")
    }

    pub(crate) fn fixture_config_with_mode(mode: &str) -> SpeechCaptureConfig {
        let binary = std::env::current_exe().unwrap();
        SpeechCaptureConfig::from_preferences(
            &AsrPreferences {
                audio_backend: "pulse".into(),
                device_id: "fixture".into(),
                input_mode: mode.into(),
                ..Default::default()
            },
            binary.clone(),
            binary,
        )
        .unwrap()
    }

    async fn start_fixture(
        owner: &mut SpeechSessionController,
        hold: Option<uuid::Uuid>,
    ) -> mpsc::Sender<super::super::device::DeviceError> {
        start_fixture_with_config(owner, hold, fixture_config()).await
    }

    pub(crate) async fn start_fixture_with_config(
        owner: &mut SpeechSessionController,
        hold: Option<uuid::Uuid>,
        config: SpeechCaptureConfig,
    ) -> mpsc::Sender<super::super::device::DeviceError> {
        let (send, receive) = mpsc::channel(1);
        let receive = Arc::new(tokio::sync::Mutex::new(receive));
        owner
            .start_with(
                fixture_handler(),
                CancellationToken::new(),
                config,
                hold,
                move |_| Ok(Box::new(FixtureCapture(receive.clone()))),
            )
            .await
            .unwrap();
        send
    }

    #[tokio::test]
    async fn controller_fences_replaced_capture_and_exact_hold_release() {
        let mut owner = SpeechSessionController::default();
        let mut observed = owner.observe();
        let idle = observed.borrow_and_update().stamp();
        let hold_a = uuid::Uuid::new_v4();
        let _capture_a = start_fixture(&mut owner, Some(hold_a)).await;
        let a = owner.observation().stamp();
        assert_eq!(a.phase, SpeechSessionPhase::Listening);
        assert_ne!(idle.generation, a.generation);
        assert_eq!(
            owner.active.as_ref().unwrap().hold,
            HoldOwner::Scoped(hold_a)
        );
        assert!(matches!(
            owner.require_stamp(idle).await,
            Err(SpeechCaptureError::StaleSession)
        ));
        assert!(owner.begin_hold(a, hold_a).await.is_ok());
        assert!(matches!(
            owner.begin_hold(a, uuid::Uuid::new_v4()).await,
            Err(SpeechCaptureError::HoldConflict)
        ));
        owner.stop().await;
        let hold_b = uuid::Uuid::new_v4();
        let capture_b = start_fixture(&mut owner, Some(hold_b)).await;
        let b = observed.borrow_and_update().stamp();
        assert_eq!(b.phase, a.phase);
        assert_ne!(a.generation, b.generation);
        assert!(matches!(
            owner.require_stamp(a).await,
            Err(SpeechCaptureError::StaleSession)
        ));
        assert!(matches!(
            owner.begin_hold(a, hold_a).await,
            Err(SpeechCaptureError::StaleSession)
        ));
        owner.end_hold(hold_a).await;
        assert_eq!(
            owner.active.as_ref().unwrap().hold,
            HoldOwner::Scoped(hold_b)
        );
        owner.end_hold(hold_b).await;
        assert_eq!(owner.active.as_ref().unwrap().hold, HoldOwner::Released);
        let hold_c = uuid::Uuid::new_v4();
        owner.begin_hold(b, hold_c).await.unwrap();
        owner.end_hold(hold_b).await;
        assert_eq!(
            owner.active.as_ref().unwrap().hold,
            HoldOwner::Scoped(hold_c)
        );
        capture_b
            .send(super::super::device::DeviceError::Stopped(
                "fixture loss".into(),
            ))
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if observed.borrow_and_update().snapshot.phase == SpeechSessionPhase::Failed {
                    break;
                }
                observed.changed().await.unwrap();
            }
        })
        .await
        .unwrap();
        assert!(matches!(
            owner.require_stamp(b).await,
            Err(SpeechCaptureError::StaleSession)
        ));
        let hold_d = uuid::Uuid::new_v4();
        let _capture_d = start_fixture(&mut owner, Some(hold_d)).await;
        owner.end_hold(hold_c).await;
        assert_eq!(
            owner.active.as_ref().unwrap().hold,
            HoldOwner::Scoped(hold_d)
        );
        for pressed in [true, false] {
            assert!(matches!(
                owner.press(pressed).await,
                Err(SpeechCaptureError::HoldConflict)
            ));
        }
        assert_eq!(
            owner.active.as_ref().unwrap().hold,
            HoldOwner::Scoped(hold_d)
        );
        owner.end_hold(hold_d).await;
        owner.press(true).await.unwrap();
        assert_eq!(owner.active.as_ref().unwrap().hold, HoldOwner::Unscoped);
        let d = owner.observation().stamp();
        assert!(matches!(
            owner.begin_hold(d, uuid::Uuid::new_v4()).await,
            Err(SpeechCaptureError::HoldConflict)
        ));
        owner.press(false).await.unwrap();
        assert_eq!(owner.active.as_ref().unwrap().hold, HoldOwner::Released);
        owner.stop().await;
        assert_eq!(owner.snapshot().phase, SpeechSessionPhase::Stopped);
    }

    #[test]
    fn binding_rejects_stale_mode_threshold_and_segmentation() {
        let initial = fixture_settings();
        let changes: [fn(&mut AsrPreferences); 3] = [
            |p| p.input_mode = "radio".into(),
            |p| p.vad_threshold_milli += 1,
            |p| p.silence_ms += 32,
        ];
        for change in changes {
            let mut input = CaptureInput::new(&initial.values.speech);
            change(&mut input.preferences);
            assert!(matches!(
                fixture_config_with_mode("continuous").bind_input(input),
                Err(SpeechCaptureError::StaleSession)
            ));
        }
    }

    #[tokio::test]
    async fn stale_ptt_cannot_start_or_flush_before_reconciliation() {
        let changes: [fn(&mut SpeechSettings); 4] = [
            |s| s.asr.device_id = "other".into(),
            |s| s.asr.input_mode = "continuous".into(),
            |s| s.asr.recognition_mode = crate::settings::AsrRecognitionMode::Streaming,
            |s| s.asr_model = Some(ready_runtime("first", 'b')),
        ];
        for change in changes {
            for game in [false, true] {
                let mut initial = fixture_settings();
                Arc::make_mut(&mut initial).values.speech.asr.input_mode = "push_to_talk".into();
                let (settings, updates) = watch::channel(initial.clone());
                let (_runtime, status) = watch::channel(ready_runtime("first", 'a'));
                let mut owner = SpeechSessionController::with_sources(updates, status);
                owner.reconciled_input(&initial.values.speech);
                let config = fixture_config()
                    .bind_input(CaptureInput::new(&initial.values.speech))
                    .unwrap();
                let config = if game {
                    config.with_one_shot_hold()
                } else {
                    config
                };
                let hold = uuid::Uuid::new_v4();
                let _send = start_fixture_with_config(&mut owner, Some(hold), config).await;
                let stamp = owner.observation().stamp();
                settings.send_modify(|s| change(&mut Arc::make_mut(s).values.speech));
                owner.end_hold(uuid::Uuid::new_v4()).await;
                assert_eq!(owner.observation().stamp(), stamp);
                if game {
                    assert!(matches!(
                        owner.finish_hold(hold).await,
                        Err(SpeechCaptureError::StaleSession)
                    ));
                } else {
                    assert!(matches!(
                        owner.begin_hold(stamp, hold).await,
                        Err(SpeechCaptureError::StaleSession)
                    ));
                    owner.end_hold(hold).await;
                }
                assert_eq!(owner.snapshot().phase, SpeechSessionPhase::Stopped);
            }
        }
    }

    #[tokio::test]
    async fn unscoped_ptt_cannot_interrupt_vad_or_suspended_scoped_hold() {
        for hold in [None, Some(uuid::Uuid::new_v4())] {
            let mut owner = SpeechSessionController::default();
            let config = if hold.is_some() {
                fixture_config()
            } else {
                fixture_config().with_voice_activity()
            };
            let _send = start_fixture_with_config(&mut owner, hold, config).await;
            for pressed in [true, false] {
                assert!(matches!(
                    owner.press(pressed).await,
                    Err(SpeechCaptureError::HoldConflict)
                ));
            }
            let suspended = owner.suspend().await.unwrap();
            assert!(matches!(
                owner.press(false).await,
                Err(SpeechCaptureError::HoldConflict)
            ));
            owner.resume(suspended).await.unwrap();
            assert_eq!(
                owner.active.as_ref().unwrap().hold,
                hold.map_or(HoldOwner::Released, HoldOwner::Scoped)
            );
            owner.stop().await;
        }
    }

    #[tokio::test]
    async fn one_shot_hold_is_owned_until_release_and_cannot_be_resumed() {
        let mut owner = SpeechSessionController::default();
        let hold = uuid::Uuid::new_v4();
        let _send = start_fixture_with_config(
            &mut owner,
            Some(hold),
            fixture_config().with_one_shot_hold(),
        )
        .await;
        let mut observed = owner.observe();
        let stamp = observed.borrow_and_update().stamp();
        assert!(!observed.borrow().manual_hold);
        assert!(matches!(
            owner.press(false).await,
            Err(SpeechCaptureError::HoldConflict)
        ));
        assert!(matches!(
            owner.begin_hold(stamp, uuid::Uuid::new_v4()).await,
            Err(SpeechCaptureError::HoldConflict)
        ));
        assert!(matches!(
            owner.finish_hold(uuid::Uuid::new_v4()).await,
            Err(SpeechCaptureError::HoldConflict)
        ));
        owner.finish_hold(hold).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if observed.borrow_and_update().snapshot.phase == SpeechSessionPhase::Stopped {
                    break;
                }
                observed.changed().await.unwrap();
            }
        })
        .await
        .unwrap();
        assert_eq!(observed.borrow().generation, stamp.generation);

        let _send = start_fixture_with_config(
            &mut owner,
            Some(hold),
            fixture_config().with_one_shot_hold(),
        )
        .await;
        assert!(owner.suspend().await.is_none());
        assert_eq!(owner.snapshot().phase, SpeechSessionPhase::Stopped);
    }

    #[tokio::test]
    async fn game_voice_activity_is_restarted_only_by_the_game_owner() {
        let mut owner = SpeechSessionController::default();
        let _send = start_fixture_with_config(
            &mut owner,
            None,
            fixture_config().with_game_voice_activity(),
        )
        .await;
        assert_eq!(owner.snapshot().phase, SpeechSessionPhase::Listening);
        assert!(owner.suspend().await.is_none());
        assert_eq!(owner.snapshot().phase, SpeechSessionPhase::Stopped);
    }

    #[tokio::test]
    async fn automatic_capture_cannot_be_acquired_by_a_manual_hold() {
        let mut owner = SpeechSessionController::default();
        let idle = owner.observation().stamp();
        let hold = uuid::Uuid::new_v4();
        let result = owner
            .start_with(
                fixture_handler(),
                CancellationToken::new(),
                fixture_config().with_voice_activity(),
                Some(hold),
                |_| panic!("invalid hold must not initialize a device"),
            )
            .await;
        assert!(matches!(result, Err(SpeechCaptureError::HoldConflict)));
        assert_eq!(owner.observation().stamp(), idle);
        let _send =
            start_fixture_with_config(&mut owner, None, fixture_config().with_voice_activity())
                .await;
        let listening = owner.observation();
        assert_eq!(listening.snapshot.phase, SpeechSessionPhase::Listening);
        assert!(!listening.manual_hold);
        assert!(matches!(
            owner.begin_hold(listening.stamp(), hold).await,
            Err(SpeechCaptureError::HoldConflict)
        ));
        owner.stop().await;
        let _manual = start_fixture(&mut owner, None).await;
        assert!(owner.observation().manual_hold);
        owner.stop().await;
        assert!(!owner.observation().manual_hold);
    }

    #[tokio::test]
    async fn suspension_and_idle_intent_are_invalidated_by_later_start_or_stop() {
        let mut owner = SpeechSessionController::default();
        let initial = owner.observation().stamp();
        owner.stop().await;
        assert!(matches!(
            owner.require_stamp(initial).await,
            Err(SpeechCaptureError::StaleSession)
        ));
        let _capture = start_fixture(&mut owner, None).await;
        let suspension = owner.suspend().await.unwrap();
        let suspended = owner.observation().stamp();
        assert_eq!(suspension.epoch, suspended.generation);
        let _replacement = start_fixture(&mut owner, None).await;
        assert!(matches!(
            owner.resume(suspension).await,
            Err(SpeechCaptureError::StaleSuspension)
        ));
        owner.stop().await;
        assert!(matches!(
            owner.require_stamp(suspended).await,
            Err(SpeechCaptureError::StaleSession)
        ));
    }

    #[tokio::test]
    async fn suspension_restores_continuous_radio_and_push_to_talk_modes() {
        for (mode, expected_hold) in [
            ("continuous", HoldOwner::Released),
            ("radio", HoldOwner::Unscoped),
            ("push_to_talk", HoldOwner::Released),
        ] {
            let mut owner = SpeechSessionController::default();
            let _send =
                start_fixture_with_config(&mut owner, None, fixture_config_with_mode(mode)).await;
            assert_eq!(owner.active.as_ref().unwrap().hold, expected_hold);
            let suspended = owner.suspend().await.unwrap();
            assert_eq!(owner.snapshot().phase, SpeechSessionPhase::Stopped);
            owner.resume(suspended).await.unwrap();
            assert_eq!(owner.snapshot().phase, SpeechSessionPhase::Listening);
            assert_eq!(owner.active.as_ref().unwrap().hold, expected_hold);
            assert_eq!(owner.observation().manual_hold, mode == "push_to_talk");
            owner.stop().await;
        }
    }

    #[tokio::test]
    async fn suspension_restores_manual_press_and_scoped_hold() {
        let mut owner = SpeechSessionController::default();
        let _capture = start_fixture(&mut owner, None).await;
        owner.press(true).await.unwrap();
        let suspended = owner.suspend().await.unwrap();
        owner.resume(suspended).await.unwrap();
        assert_eq!(owner.active.as_ref().unwrap().hold, HoldOwner::Unscoped);
        owner.press(false).await.unwrap();
        assert_eq!(owner.active.as_ref().unwrap().hold, HoldOwner::Released);

        let hold = uuid::Uuid::new_v4();
        let stamp = owner.observation().stamp();
        owner.begin_hold(stamp, hold).await.unwrap();
        let suspended = owner.suspend().await.unwrap();
        owner.resume(suspended).await.unwrap();
        assert_eq!(owner.active.as_ref().unwrap().hold, HoldOwner::Scoped(hold));
        owner.end_hold(hold).await;
        assert_eq!(owner.active.as_ref().unwrap().hold, HoldOwner::Released);
        owner.stop().await;
    }

    #[tokio::test]
    async fn suspension_release_revokes_only_the_matching_hold() {
        let mut owner = SpeechSessionController::default();
        let id = uuid::Uuid::new_v4();
        let _capture = start_fixture(&mut owner, Some(id)).await;
        let suspended = owner.suspend().await.unwrap();
        owner.end_hold(uuid::Uuid::new_v4()).await;
        owner.resume(suspended).await.unwrap();
        assert_eq!(owner.active.as_ref().unwrap().hold, HoldOwner::Scoped(id));

        let suspended = owner.suspend().await.unwrap();
        let duplicate = suspended.clone();
        owner.end_hold(id).await;
        for ticket in [suspended, duplicate] {
            assert!(matches!(
                owner.resume(ticket).await,
                Err(SpeechCaptureError::StaleSuspension)
            ));
        }
        assert!(owner.active.is_none());
        assert_eq!(owner.snapshot().phase, SpeechSessionPhase::Stopped);
    }

    #[tokio::test]
    async fn suspension_release_prevents_manual_and_radio_reopen() {
        for mode in ["push_to_talk", "radio"] {
            let mut owner = SpeechSessionController::default();
            let _capture =
                start_fixture_with_config(&mut owner, None, fixture_config_with_mode(mode)).await;
            if mode == "push_to_talk" {
                owner.press(true).await.unwrap();
            }
            let suspended = owner.suspend().await.unwrap();
            owner.press(false).await.unwrap();
            assert!(matches!(
                owner.resume(suspended).await,
                Err(SpeechCaptureError::StaleSuspension)
            ));
            assert!(owner.active.is_none());
        }

        let mut owner = SpeechSessionController::default();
        let _capture =
            start_fixture_with_config(&mut owner, None, fixture_config_with_mode("radio")).await;
        owner.press(false).await.unwrap();
        assert!(owner.suspend().await.is_none());
        assert_eq!(owner.snapshot().phase, SpeechSessionPhase::Stopped);
    }

    #[tokio::test]
    async fn suspension_unavailable_asr_cancels_capture_but_recovery_does_not() {
        let mut owner = SpeechSessionController::default();
        let _capture = start_fixture(&mut owner, None).await;
        let stop = owner.active.as_ref().unwrap().stop.clone();
        report_capture_health(
            &owner.sender,
            owner.epoch,
            &stop,
            AsrCaptureHealth::Recovering,
        );
        assert!(!stop.is_cancelled());
        assert_eq!(owner.snapshot().phase, SpeechSessionPhase::Listening);
        report_capture_health(
            &owner.sender,
            owner.epoch,
            &stop,
            AsrCaptureHealth::Unavailable,
        );
        assert!(stop.is_cancelled());
        assert_eq!(owner.snapshot().phase, SpeechSessionPhase::Failed);
        assert!(!owner.observation().manual_hold);
        assert!(owner.suspend().await.is_none());
        assert!(owner.active.is_none());
    }

    #[tokio::test]
    async fn suspension_reopen_failure_is_terminal() {
        let mut owner = SpeechSessionController::default();
        let _capture = start_fixture(&mut owner, None).await;
        let mut suspended = owner.suspend().await.unwrap();
        suspended.request.open = Arc::new(|_| {
            Err(super::super::device::DeviceError::Stopped("fixture loss".into()).into())
        });
        let duplicate = suspended.clone();
        assert!(matches!(
            owner.resume(suspended).await,
            Err(SpeechCaptureError::Session(_))
        ));
        assert_eq!(owner.snapshot().phase, SpeechSessionPhase::Failed);
        assert!(owner.active.is_none());
        assert!(matches!(
            owner.resume(duplicate).await,
            Err(SpeechCaptureError::StaleSuspension)
        ));
    }

    #[test]
    fn capture_profile_preserves_configured_duration_and_modes() {
        let binary = std::env::current_exe().unwrap();
        let mut settings = AsrPreferences {
            device_id: "mic0".into(),
            audio_backend: "pulse".into(),
            input_mode: "continuous".into(),
            ..Default::default()
        };
        let automatic =
            SpeechCaptureConfig::from_preferences(&settings, binary.clone(), binary.clone())
                .unwrap();
        assert_eq!(automatic.segment_config().mode, SpeechMode::Automatic);
        assert_eq!(
            automatic.segment.max_segment_frames,
            (settings.max_speech_ms as usize).div_ceil(FRAME_MS)
        );
        settings.max_speech_ms = 600_000;
        let long = SpeechCaptureConfig::from_preferences(&settings, binary.clone(), binary.clone())
            .unwrap();
        assert_eq!(long.segment.max_segment_frames, 37_500);
        assert!(
            SpeechSegmenter::new(EarshotVad::new(long.threshold), long.segment_config()).is_ok()
        );
        assert_eq!(automatic.segment.pre_roll_frames, 25);
        settings.input_mode = "radio".into();
        let radio =
            SpeechCaptureConfig::from_preferences(&settings, binary.clone(), binary.clone())
                .unwrap();
        assert_eq!(radio.mode(), CaptureMode::Radio);
        assert_eq!(radio.segment_config().mode, SpeechMode::PushToTalk);
        let automatic = radio.with_voice_activity();
        assert_eq!(automatic.segment_config().mode, SpeechMode::Automatic);
        assert_eq!(automatic.mode(), CaptureMode::Continuous);
        settings.input_mode = "push_to_talk".into();
        let held = SpeechCaptureConfig::from_preferences(&settings, binary.clone(), binary.clone())
            .unwrap();
        assert_eq!(held.mode(), CaptureMode::PushToTalk);
        assert_eq!(held.segment_config().mode, SpeechMode::PushToTalk);
        settings.audio_backend = "unsupported".into();
        assert!(SpeechCaptureConfig::from_preferences(&settings, binary.clone(), binary).is_err());
    }
    #[test]
    fn device_identity_is_not_guessed() {
        let settings = AsrPreferences {
            device_id: String::new(),
            ..Default::default()
        };
        let result =
            SpeechCaptureConfig::from_preferences(&settings, PathBuf::new(), PathBuf::new());
        assert!(matches!(result, Err(SpeechCaptureError::Invalid(_))));
    }
}

#[cfg(test)]
mod asr_diagnostic_tests {
    use super::*;

    #[test]
    fn only_a_native_timeout_is_shown_with_safe_details() {
        assert_eq!(
            asr_timeout_details(
                "ASR failed: native worker timed out during stream_finish after 10s"
            ),
            Some(("stream_finish", 10))
        );
        assert_eq!(
            asr_timeout_details("ASR failed: native worker timed out during infer after 45s"),
            Some(("infer", 45))
        );
        assert_eq!(
            asr_timeout_details(
                "ASR failed: native worker timed out during stream_push after 10s token=private"
            ),
            None
        );
        assert_eq!(
            asr_timeout_details("ASR failed: native worker timed out during private after 10s"),
            None
        );
        assert_eq!(
            asr_timeout_details("ASR failed: worker returned raw error"),
            None
        );
        assert_eq!(
            asr_timeout_details("speech dispatch drain exceeded 30 seconds"),
            None
        );
    }
}
