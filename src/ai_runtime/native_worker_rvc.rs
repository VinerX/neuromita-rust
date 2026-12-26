//! Resident voice conversion. The service owns the process; a voice set supplies its data.
use std::sync::Arc;

use serde_json::json;

use super::{
    model_identity::{AiModelIdentity, WorkerImplementation},
    native_model::NativePhase,
    native_service::AiHubNativeService,
    native_speech::valid_wav,
    native_worker_package::IndexedWorkerSession,
    service_workers::WorkerClaim,
    voice_set::ResolvedRvcVoice,
};
use crate::{
    settings::{InstalledWorkerReference, WorkerExecutionPreference},
    voice::{AudioArtifact, AudioFormat, VoiceError, VoiceFuture},
};

#[derive(Clone)]
pub(super) struct TtsExtensionContext {
    pub model: InstalledWorkerReference,
    pub voice: ResolvedRvcVoice,
    pub source: crate::settings::SpeechModelReference,
    pub voice_set: super::voice_set::VoiceSetReference,
    pub pitch: i32,
}

pub(super) trait Wav2WavTtsExtension: Send + Sync {
    fn infer<'a>(
        &'a self,
        input: AudioArtifact,
        context: &'a TtsExtensionContext,
    ) -> VoiceFuture<'a>;
}

pub(super) struct RvcTtsExtension(pub Arc<AiHubNativeService>);
impl Wav2WavTtsExtension for RvcTtsExtension {
    fn infer<'a>(
        &'a self,
        input: AudioArtifact,
        context: &'a TtsExtensionContext,
    ) -> VoiceFuture<'a> {
        let owner = self.0.clone();
        let context = context.clone();
        // Retain ownership of the complete IPC exchange even if the caller drops its future.
        Box::pin(async move {
            tokio::spawn(async move { owner.convert_rvc(input, context).await })
                .await
                .map_err(|error| VoiceError::Generation(error.to_string()))?
                .map_err(VoiceError::Generation)
        })
    }
}

/// The process is exclusively owned by the slot. Its published lifecycle
/// projection stays available during correlated IPC, without a second process owner.
pub(super) struct RvcOwner {
    slot: tokio::sync::Mutex<Option<RvcSession>>,
    observed: tokio::sync::watch::Sender<super::runtime_status::ServiceRuntimeStatus>,
    changed: tokio::sync::watch::Sender<()>,
}

impl RvcOwner {
    pub fn new(changed: tokio::sync::watch::Sender<()>) -> Self {
        Self {
            slot: tokio::sync::Mutex::new(None),
            observed: tokio::sync::watch::channel(Default::default()).0,
            changed,
        }
    }

    pub async fn lock(&self) -> RvcGuard<'_> {
        RvcGuard {
            owner: self,
            slot: self.slot.lock().await,
        }
    }

    pub fn try_lock(&self) -> Result<RvcGuard<'_>, tokio::sync::TryLockError> {
        Ok(RvcGuard {
            owner: self,
            slot: self.slot.try_lock()?,
        })
    }

    pub fn snapshot(&self) -> super::runtime_status::ServiceRuntimeStatus {
        // Refresh external liveness when idle; busy inference retains the last
        // published loaded model rather than pretending the worker disappeared.
        drop(self.try_lock().ok());
        self.observed.borrow().clone()
    }
}

pub(super) struct RvcGuard<'a> {
    owner: &'a RvcOwner,
    slot: tokio::sync::MutexGuard<'a, Option<RvcSession>>,
}
impl std::ops::Deref for RvcGuard<'_> {
    type Target = Option<RvcSession>;
    fn deref(&self) -> &Self::Target {
        &self.slot
    }
}
impl std::ops::DerefMut for RvcGuard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.slot
    }
}
impl RvcGuard<'_> {
    pub fn publish(&mut self) {
        let next = self
            .slot
            .as_mut()
            .map(RvcSession::runtime_status)
            .unwrap_or_default();
        if self.owner.observed.send_if_modified(|old| {
            if *old == next {
                false
            } else {
                *old = next;
                true
            }
        }) {
            self.owner.changed.send_replace(());
        }
    }
}
impl Drop for RvcGuard<'_> {
    fn drop(&mut self) {
        self.publish();
    }
}

pub(super) struct RvcSession {
    worker: IndexedWorkerSession,
    model: InstalledWorkerReference,
    execution: WorkerExecutionPreference,
    voice: ResolvedRvcVoice,
    _claim: WorkerClaim,
}

impl RvcSession {
    pub fn new(
        worker: IndexedWorkerSession,
        model: InstalledWorkerReference,
        execution: WorkerExecutionPreference,
        voice: ResolvedRvcVoice,
        claim: WorkerClaim,
    ) -> Self {
        Self {
            worker,
            model,
            execution,
            voice,
            _claim: claim,
        }
    }

    pub fn matches(
        &self,
        model: &InstalledWorkerReference,
        execution: WorkerExecutionPreference,
    ) -> bool {
        &self.model == model && self.execution == execution
    }

    pub fn uses_voice(&self, voice: &ResolvedRvcVoice) -> bool {
        &self.voice == voice
    }

    pub fn identity(&self) -> AiModelIdentity {
        AiModelIdentity {
            model_id: self.model.model_id.clone(),
            implementation: WorkerImplementation::Rust,
            source: Some(super::model_identity::NativeModelSource::from_key(
                &self.model.package_id,
            )),
        }
    }

    pub(super) fn runtime_status(&mut self) -> super::runtime_status::ServiceRuntimeStatus {
        super::runtime_status::ServiceRuntimeStatus::from_native(
            &self.worker.poll_liveness(),
            Some(self.model.package_id.clone()),
        )
    }

    pub fn poll_ready(&mut self) -> bool {
        self.worker.poll_liveness().phase == NativePhase::Ready
    }

    pub async fn convert(
        &mut self,
        input: AudioArtifact,
        voice: ResolvedRvcVoice,
        pitch: i32,
    ) -> Result<AudioArtifact, String> {
        if input.format != AudioFormat::Wave
            || !input.bytes.get(24..28).is_some_and(|rate| {
                valid_wav(&input.bytes, u32::from_le_bytes(rate.try_into().unwrap()))
            })
        {
            return Err("RVC requires bounded PCM16 WAV".into());
        }
        if self.voice != voice {
            self.worker.set_rvc_voice(&voice).await?;
            self.voice = voice;
        }
        let input_rate = u32::from_le_bytes(input.bytes[24..28].try_into().unwrap());
        let channels = u16::from_le_bytes(input.bytes[22..24].try_into().unwrap()) as usize;
        let input_samples = (input.bytes.len() - 44) / (channels * 2);
        let result = self
            .worker
            .infer_wav(
                json!({"pitch_shift_semitones":pitch}),
                "input",
                &input.bytes,
            )
            .await
            .map_err(|error| format!("RVC conversion failed: {error}"))?;
        if result["sample_rate_hz"] != 40_000
            || result["input_sample_rate_hz"] != input_rate
            || result["input_samples"].as_u64() != Some(input_samples as u64)
        {
            return Err("Invalid RVC input/output sample metadata".into());
        }
        let wav = self.worker.read_output(&result["output"])?;
        if !valid_wav(&wav, 40_000)
            || wav[22..24] != [1, 0]
            || result["output_samples"].as_u64() != Some(((wav.len() - 44) / 2) as u64)
        {
            return Err("Invalid RVC output WAV or sample count".into());
        }
        Ok(AudioArtifact {
            format: AudioFormat::Wave,
            bytes: wav.into(),
        })
    }

    pub async fn abort(self) -> Result<(), String> {
        self.worker.abort().await
    }

    pub async fn stop(self) -> Result<(), String> {
        self.worker.stop().await.map_err(|error| error.to_string())
    }
}
