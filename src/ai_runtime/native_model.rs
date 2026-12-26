//! Native model executable process, with one long-lived correlated IPC session.
//! This owner does not install runtimes, interpret tensors, or infer model readiness from disk.

use std::{
    ffi::OsString,
    io::Read,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use super::native_speech::NativeSpeechCapability;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, BufWriter},
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Command},
    time::timeout,
};
use uuid::Uuid;

const PROTOCOL_VERSION: u32 = 1;
const MAX_FRAME_BYTES: usize = 1024 * 1024;
const INLINE_PCM_TRANSPORT: &str = "pcm_i16le_base64_v1";
const MAX_INLINE_PCM_SAMPLES: u64 = 160_000;
const MAX_SPEECH_FRAME_BYTES: usize = 24 * 1024 * 1024;
const MAX_WORKER_ERROR_CHARS: usize = 2048;
pub(crate) const WORKER_PRECOMPILE_DEADLINE: Duration = Duration::from_secs(180);
const EXTENDED_SPEECH_DEADLINE: Duration = Duration::from_secs(180);
const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);

pub use crate::ai_contract::NativeBackend;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativePhase {
    Started,
    Loaded,
    Warm,
    Ready,
    Failed,
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeFailure {
    Process,
    Timeout,
    Protocol,
    Worker,
}

impl NativeFailure {
    fn from_error(error: &NativeModelError) -> Self {
        match error {
            NativeModelError::Timeout { .. } => Self::Timeout,
            NativeModelError::Protocol => Self::Protocol,
            NativeModelError::Remote { .. } => Self::Worker,
            _ => Self::Process,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeModelSnapshot {
    pub model_id: String,
    pub backend: NativeBackend,
    pub session_id: Uuid,
    pub phase: NativePhase,
    pub last_failure: Option<NativeFailure>,
}

#[derive(Debug, Clone)]
pub struct NativeModelLaunch {
    pub model_id: String,
    pub executable: PathBuf,
    pub executable_sha256: [u8; 32],
    pub model_directory: PathBuf,
    pub runtime_directory: PathBuf,
    pub backend: NativeBackend,
    pub request_timeout: Duration,
    pub speech_contract_version: Option<u32>,
    pub speech_capabilities: Vec<NativeSpeechCapability>,
}

#[derive(Debug, Error)]
pub enum NativeModelError {
    #[error("invalid native model launch configuration: {0}")]
    Invalid(&'static str),
    #[error("native model filesystem/process failure: {0}")]
    Io(#[from] std::io::Error),
    #[error("native model executable does not match its pinned SHA-256")]
    Integrity,
    #[error("native worker timed out during {operation} after {deadline:?}")]
    Timeout {
        operation: &'static str,
        deadline: Duration,
        stage: &'static str,
    },
    #[error("native model process exited unexpectedly")]
    Exited,
    #[error("native model IPC protocol mismatch")]
    Protocol,
    #[error("native worker rejected {operation}: {detail}")]
    Remote {
        operation: &'static str,
        detail: String,
    },
    #[error("native model operation is invalid in the current lifecycle phase")]
    Phase,
}

#[derive(Serialize)]
struct WorkerRequest<'a> {
    version: u32,
    id: Uuid,
    command: &'a str,
    payload: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkerResponse {
    version: u32,
    id: Uuid,
    ok: bool,
    result: Value,
    error: Option<String>,
}

fn valid_model_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn check_path(path: &Path, directory: bool) -> Result<(), NativeModelError> {
    if !path.is_absolute() {
        return Err(NativeModelError::Invalid("paths must be absolute"));
    }
    for ancestor in path.ancestors() {
        let metadata = std::fs::symlink_metadata(ancestor)?;
        if metadata.file_type().is_symlink() {
            return Err(NativeModelError::Invalid(
                "symlink in managed native model path",
            ));
        }
    }
    let metadata = std::fs::symlink_metadata(path)?;
    if (directory && !metadata.is_dir()) || (!directory && !metadata.is_file()) {
        return Err(NativeModelError::Invalid("wrong native model path kind"));
    }
    Ok(())
}

impl NativeModelLaunch {
    pub fn validate(&self) -> Result<(), NativeModelError> {
        if !valid_model_id(&self.model_id) || self.request_timeout.is_zero() {
            return Err(NativeModelError::Invalid("model id or deadline"));
        }
        self.validate_files()
    }

    fn validate_files(&self) -> Result<(), NativeModelError> {
        check_path(&self.executable, false)?;
        let mut input = std::fs::File::open(&self.executable)?;
        if input.metadata()?.len() > 512 * 1024 * 1024 {
            return Err(NativeModelError::Invalid(
                "native executable exceeds size limit",
            ));
        }
        let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
        let mut buffer = [0u8; 65536];
        loop {
            let read = input.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            digest.update(&buffer[..read]);
        }
        if digest.finish().as_ref() != self.executable_sha256 {
            return Err(NativeModelError::Integrity);
        }
        check_path(&self.model_directory, true)?;
        check_path(&self.runtime_directory, true)?;
        Ok(())
    }
}

async fn read_frame(
    stdout: &mut BufReader<ChildStdout>,
    max_bytes: usize,
) -> Result<Vec<u8>, NativeModelError> {
    let mut result = Vec::new();
    loop {
        let bytes = stdout.fill_buf().await?;
        if bytes.is_empty() {
            return Err(NativeModelError::Exited);
        }
        let count = bytes
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(bytes.len(), |index| index + 1);
        if result.len() + count > max_bytes {
            return Err(NativeModelError::Protocol);
        }
        result.extend_from_slice(&bytes[..count]);
        stdout.consume(count);
        if result.ends_with(b"\n") {
            return Ok(result);
        }
    }
}

// Only exact known markers enter diagnostics. Arbitrary child stderr (including panic
// payloads, sample data, credentials and file names) is drained but never recorded.
const WORKER_LOG_TARGET: &str = "neuromita::diagnostics::worker";
const STDERR_MARKER_LIMIT: usize = 96;

struct WorkerStderr {
    line: [u8; STDERR_MARKER_LIMIT],
    len: usize,
    discarded: bool,
    matched: u64,
    unknown: u64,
    latest: Option<&'static str>,
    last_failure: Option<&'static str>,
}

impl Default for WorkerStderr {
    fn default() -> Self {
        Self {
            line: [0; STDERR_MARKER_LIMIT],
            len: 0,
            discarded: false,
            matched: 0,
            unknown: 0,
            latest: None,
            last_failure: None,
        }
    }
}

impl WorkerStderr {
    fn append(&mut self, input: &[u8]) {
        for &byte in input {
            if byte == b'\n' {
                self.finish_line();
            } else if self.len < self.line.len() {
                self.line[self.len] = byte;
                self.len += 1;
            } else {
                self.discarded = true;
            }
        }
    }

    fn finish_line(&mut self) {
        let line = &self.line[..self.len];
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let marker = if self.discarded {
            None
        } else {
            match line {
                b"NEUROMITA_WORKER_DIAG_V1 ready" => Some("ready"),
                b"NEUROMITA_WORKER_DIAG_V1 load_started" => Some("load_started"),
                b"NEUROMITA_WORKER_DIAG_V1 infer_started" => Some("infer_started"),
                b"NEUROMITA_WORKER_DIAG_V1 stream_push_started" => Some("stream_push_started"),
                b"NEUROMITA_WORKER_DIAG_V1 stream_finish_started" => Some("stream_finish_started"),
                b"NEUROMITA_WORKER_DIAG_V1 stream_decode_started" => Some("stream_decode_started"),
                b"NEUROMITA_WORKER_DIAG_V1 stream_input_failed" => Some("stream_input_failed"),
                b"NEUROMITA_WORKER_DIAG_V1 stream_decode_failed" => Some("stream_decode_failed"),
                b"NEUROMITA_WORKER_DIAG_V1 response_started" => Some("response_started"),
                b"NEUROMITA_WORKER_DIAG_V1 request_rejected" => Some("request_rejected"),
                b"NEUROMITA_WORKER_DIAG_V1 input_failed" => Some("input_failed"),
                b"NEUROMITA_WORKER_DIAG_V1 output_failed" => Some("output_failed"),
                _ => None,
            }
        };
        if let Some(marker) = marker {
            self.matched = self.matched.saturating_add(1);
            self.latest = Some(marker);
            if marker.ends_with("_failed") || marker == "request_rejected" {
                self.last_failure = Some(marker);
            }
        } else if self.len > 0 {
            self.unknown = self.unknown.saturating_add(1);
        }
        self.len = 0;
        self.discarded = false;
    }
}

async fn drain_worker_stderr(mut stderr: ChildStderr, summary: Arc<Mutex<WorkerStderr>>) {
    let mut buffer = [0; 4096];
    loop {
        match stderr.read(&mut buffer).await {
            Ok(0) | Err(_) => {
                if let Ok(mut summary) = summary.lock()
                    && summary.len > 0
                {
                    summary.finish_line();
                }
                break;
            }
            Ok(read) => {
                if let Ok(mut summary) = summary.lock() {
                    summary.append(&buffer[..read]);
                }
                tokio::task::yield_now().await;
            }
        }
    }
}

async fn exchange(
    stdin: &mut BufWriter<ChildStdin>,
    stdout: &mut BufReader<ChildStdout>,
    command: &'static str,
    payload: Value,
    max_bytes: usize,
    id: Uuid,
    stage: &mut &'static str,
) -> Result<Value, NativeModelError> {
    *stage = "encode";
    let request = serde_json::to_vec(&WorkerRequest {
        version: PROTOCOL_VERSION,
        id,
        command,
        payload,
    })
    .map_err(|_| NativeModelError::Protocol)?;
    if request.len() + 1 > max_bytes {
        return Err(NativeModelError::Protocol);
    }
    *stage = "send";
    stdin.write_all(&request).await?;
    stdin.write_all(b"\n").await?;
    stdin.flush().await?;
    *stage = "receive";
    let bytes = read_frame(stdout, max_bytes).await?;
    *stage = "decode";
    let response: WorkerResponse =
        serde_json::from_slice(&bytes).map_err(|_| NativeModelError::Protocol)?;
    if response.version != PROTOCOL_VERSION || response.id != id {
        return Err(NativeModelError::Protocol);
    }
    if !response.ok || response.error.is_some() {
        let detail = response
            .error
            .as_deref()
            .map(str::trim)
            .filter(|error| !error.is_empty())
            .unwrap_or("worker returned no error details")
            .chars()
            .take(MAX_WORKER_ERROR_CHARS)
            .map(|character| {
                if character.is_control() {
                    ' '
                } else {
                    character
                }
            })
            .collect();
        return Err(NativeModelError::Remote {
            operation: command,
            detail,
        });
    }
    Ok(response.result)
}

pub struct NativeModelProcess {
    child: Child,
    stdin: BufWriter<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    launch: NativeModelLaunch,
    session_id: Uuid,
    phase: NativePhase,
    last_failure: Option<NativeFailure>,
    vendor_contract: Option<VendorWorkerContract>,
    asr_capabilities: Option<super::speech::AsrCapabilities>,
    inline_asr_pcm: bool,
    precompile_profiles: bool,
    stderr: Arc<Mutex<WorkerStderr>>,
}

// A dropped request may have written a partial frame or left a reply in stdout.
struct PendingExchange<'a> {
    process: &'a mut NativeModelProcess,
    completed: bool,
}

impl Drop for PendingExchange<'_> {
    fn drop(&mut self) {
        if !self.completed {
            self.process.phase = NativePhase::Failed;
            self.process.last_failure = Some(NativeFailure::Protocol);
            let _ = self.process.child.start_kill();
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum VendorWorkerContract {
    Beats,
    Silero,
    OmniVoice,
    Whisper,
    Semantic,
    GigaAm,
    F5,
    FishSpeech,
    Rvc,
}

fn worker_deadline(
    command: &str,
    contract: Option<VendorWorkerContract>,
    backend: NativeBackend,
    request_timeout: Duration,
) -> Duration {
    match (command, contract) {
        ("precompile", _) => WORKER_PRECOMPILE_DEADLINE,
        ("stream_start" | "stream_push" | "stream_finish" | "stream_cancel", _) => {
            request_timeout.min(Duration::from_secs(10))
        }
        // Semantic startup can include GPU initialization and cold weight reads.
        ("capabilities" | "load" | "warmup", Some(VendorWorkerContract::Semantic)) => {
            super::native_service::INDEXED_WORKER_START_DEADLINE
        }
        ("warmup", Some(VendorWorkerContract::Rvc))
        | ("warmup" | "infer", Some(VendorWorkerContract::F5)) => {
            request_timeout.max(EXTENDED_SPEECH_DEADLINE)
        }
        ("infer", Some(VendorWorkerContract::Rvc)) if backend == NativeBackend::Cpu => {
            request_timeout.max(EXTENDED_SPEECH_DEADLINE)
        }
        ("warmup" | "infer", Some(VendorWorkerContract::FishSpeech))
            if backend == NativeBackend::Trt =>
        {
            request_timeout.max(EXTENDED_SPEECH_DEADLINE)
        }
        _ => request_timeout,
    }
}

#[test]
fn cpu_voice_conversion_uses_the_extended_inference_budget_only_when_needed() {
    let ordinary = Duration::from_secs(45);
    let deadline = |cmd, backend, timeout| {
        worker_deadline(cmd, Some(VendorWorkerContract::Rvc), backend, timeout)
    };
    assert_eq!(
        deadline("infer", NativeBackend::Cpu, ordinary),
        EXTENDED_SPEECH_DEADLINE
    );
    let longer = EXTENDED_SPEECH_DEADLINE + Duration::from_secs(1);
    assert_eq!(deadline("infer", NativeBackend::Cpu, longer), longer);
    for backend in [NativeBackend::Wgpu, NativeBackend::Cuda] {
        assert_eq!(deadline("infer", backend, ordinary), ordinary);
    }
    assert_eq!(deadline("status", NativeBackend::Cpu, ordinary), ordinary);
}

#[test]
fn semantic_startup_uses_worker_budget_without_extending_inference() {
    let ordinary = Duration::from_secs(45);
    let deadline =
        |cmd, contract| worker_deadline(cmd, Some(contract), NativeBackend::Cpu, ordinary);
    for command in ["capabilities", "load", "warmup"] {
        assert_eq!(
            deadline(command, VendorWorkerContract::Semantic),
            super::native_service::INDEXED_WORKER_START_DEADLINE
        );
        assert_eq!(deadline(command, VendorWorkerContract::Silero), ordinary);
    }
    for command in ["infer", "status", "shutdown"] {
        assert_eq!(deadline(command, VendorWorkerContract::Semantic), ordinary);
    }
}

impl VendorWorkerContract {
    fn advertises_contract(self, capabilities: &Value) -> bool {
        let field = match self {
            Self::Beats => "beats_contract_version",
            Self::Silero => "silero_contract_version",
            Self::OmniVoice | Self::F5 | Self::FishSpeech => "tts_contract_version",
            Self::Whisper => "asr_contract_version",
            Self::Semantic => "semantic_contract_version",
            Self::GigaAm => "gigaam_contract_version",
            Self::Rvc => {
                let capability = &capabilities["rvc_capability"];
                return capability["kind"] == "voice_conversion"
                    && capability["hot_voice_switch"] == true
                    && capability["output_sample_rate_hz"] == 40_000;
            }
        };
        capabilities.get(field).and_then(Value::as_u64) == Some(1)
    }

    fn identity_key(self) -> &'static str {
        match self {
            Self::Rvc => "name",
            _ => "model_id",
        }
    }
}

fn gigaam_asr_capabilities(
    caps: &Value,
) -> Result<(super::speech::AsrCapabilities, bool), NativeModelError> {
    use super::speech::{AsrCapabilities, AsrStreamingCapability};
    let capability = caps
        .get("gigaam_capability")
        .filter(|value| !value.is_null());
    if capability.is_some_and(|value| !value.is_object()) {
        return Err(NativeModelError::Protocol);
    }
    let Some(stream) = capability
        .and_then(|value| value.get("streaming"))
        .filter(|value| !value.is_null())
    else {
        return Ok((AsrCapabilities::default(), false));
    };
    if stream["pcm_format"] != "f32le"
        || stream["sample_rate_hz"] != 16_000
        || stream["channels"] != 1
        || stream["max_active_streams"] != 1
    {
        return Err(NativeModelError::Protocol);
    }
    let bytes = stream["max_packet_bytes"]
        .as_u64()
        .filter(|n| *n >= 4 && *n <= 8 * 1024 * 1024 && n % 4 == 0)
        .ok_or(NativeModelError::Protocol)?;
    let samples = stream["max_utterance_samples"]
        .as_u64()
        .filter(|n| *n >= bytes / 4 && *n <= 16_000 * 600)
        .ok_or(NativeModelError::Protocol)?;
    let inline_pcm = match stream.get("packet_transport") {
        None => false,
        Some(value)
            if value.as_str() == Some(INLINE_PCM_TRANSPORT)
                && bytes / 4 <= MAX_INLINE_PCM_SAMPLES =>
        {
            true
        }
        Some(_) => return Err(NativeModelError::Protocol),
    };
    Ok((
        AsrCapabilities {
            streaming: Some(AsrStreamingCapability {
                sample_rate_hz: 16_000,
                max_packet_samples: (bytes / 4) as usize,
                max_utterance_samples: samples as usize,
            }),
        },
        inline_pcm,
    ))
}

#[cfg(test)]
#[test]
fn gigaam_streaming_capability_is_attested_not_inferred_from_version() {
    assert!(
        gigaam_asr_capabilities(&json!({"model_id":"gigaam_v4_rnnt"}))
            .unwrap()
            .0
            .streaming
            .is_none()
    );
    assert!(
        gigaam_asr_capabilities(&json!({"gigaam_capability":{"streaming":null}}))
            .unwrap()
            .0
            .streaming
            .is_none()
    );
    let mut caps = json!({"model_id":"arbitrary","gigaam_capability":{"streaming":{"pcm_format":"f32le","sample_rate_hz":16000,"channels":1,"max_packet_bytes":640000,"max_utterance_samples":4800000,"max_active_streams":1}}});
    let (legacy, inline) = gigaam_asr_capabilities(&caps).unwrap();
    assert_eq!(legacy.streaming.unwrap().max_packet_samples, 160000);
    assert!(!inline);
    caps["gigaam_capability"]["streaming"]["packet_transport"] = json!(INLINE_PCM_TRANSPORT);
    assert!(gigaam_asr_capabilities(&caps).unwrap().1);
    caps["gigaam_capability"]["streaming"]["max_packet_bytes"] = json!(640004);
    assert!(gigaam_asr_capabilities(&caps).is_err());
    caps["gigaam_capability"]["streaming"]["max_packet_bytes"] = json!(640000);
    caps["gigaam_capability"]["streaming"]["packet_transport"] = json!("unknown");
    assert!(gigaam_asr_capabilities(&caps).is_err());
    caps["gigaam_capability"]["streaming"]["packet_transport"] = json!(INLINE_PCM_TRANSPORT);
    caps["gigaam_capability"]["streaming"]["max_packet_bytes"] = json!(3);
    assert!(gigaam_asr_capabilities(&caps).is_err());
}

impl NativeModelProcess {
    pub async fn start(launch: NativeModelLaunch) -> Result<Self, NativeModelError> {
        launch.validate()?;
        let arguments = vec![
            "--model-dir".into(),
            launch.model_directory.as_os_str().into(),
            "--runtime-dir".into(),
            launch.runtime_directory.as_os_str().into(),
            "--backend".into(),
            launch.backend.as_str().into(),
        ];
        let (mut process, capabilities) = Self::spawn(launch, arguments, None).await?;
        let supported = capabilities
            .get("backends")
            .and_then(Value::as_array)
            .is_some_and(|backends| {
                backends
                    .iter()
                    .any(|backend| backend.as_str() == Some(process.launch.backend.as_str()))
            });
        let speech_attested = match process.launch.speech_contract_version {
            None => {
                capabilities.get("speech_contract_version").is_none()
                    && capabilities.get("speech_capabilities").is_none()
            }
            Some(version) => {
                capabilities
                    .get("speech_contract_version")
                    .and_then(Value::as_u64)
                    == Some(version as u64)
                    && capabilities
                        .get("speech_capabilities")
                        .cloned()
                        .and_then(|value| {
                            serde_json::from_value::<Vec<NativeSpeechCapability>>(value).ok()
                        })
                        .is_some_and(|attested| attested == process.launch.speech_capabilities)
            }
        };
        if capabilities.get("model_id").and_then(Value::as_str)
            != Some(process.launch.model_id.as_str())
            || !supported
            || !speech_attested
        {
            process.invalidate(NativeFailure::Protocol).await;
            return Err(NativeModelError::Protocol);
        }
        Ok(process)
    }

    pub(super) async fn start_vendor(
        launch: NativeModelLaunch,
        arguments: Vec<OsString>,
        contract: VendorWorkerContract,
        service: Option<&str>,
    ) -> Result<Self, NativeModelError> {
        launch.validate_files()?;
        let mut args = vec![OsString::from("--backend"), launch.backend.as_str().into()];
        args.extend(arguments);
        let (mut process, caps) = Self::spawn(launch, args, Some(contract)).await?;
        let backend = process.launch.backend.as_str();
        let backend_matches = caps.get("backend").map_or_else(
            || {
                caps.get("backends")
                    .and_then(Value::as_array)
                    .is_some_and(|list| list.iter().any(|value| value.as_str() == Some(backend)))
            },
            |value| value.as_str() == Some(backend),
        );
        let model_matches = matches!(contract, VendorWorkerContract::Silero)
            || caps.get(contract.identity_key()).and_then(Value::as_str)
                == Some(process.launch.model_id.as_str());
        if !contract.advertises_contract(&caps)
            || !backend_matches
            || !model_matches
            || service.is_some_and(|expected| {
                caps.get("service").and_then(Value::as_str) != Some(expected)
            })
        {
            process.invalidate(NativeFailure::Protocol).await;
            return Err(NativeModelError::Protocol);
        }
        process.asr_capabilities = match contract {
            VendorWorkerContract::Whisper => Some(Default::default()),
            VendorWorkerContract::GigaAm => match gigaam_asr_capabilities(&caps) {
                Ok((capability, inline_pcm)) => {
                    process.inline_asr_pcm = inline_pcm;
                    Some(capability)
                }
                Err(error) => {
                    process.invalidate(NativeFailure::Protocol).await;
                    return Err(error);
                }
            },
            _ => None,
        };
        Ok(process)
    }

    pub(super) fn asr_capabilities(&self) -> Option<super::speech::AsrCapabilities> {
        self.asr_capabilities
    }

    pub(super) fn uses_inline_asr_pcm(&self) -> bool {
        self.inline_asr_pcm
    }

    pub(super) async fn asr_stream_command(
        &mut self,
        command: &'static str,
        payload: Value,
    ) -> Result<Value, NativeModelError> {
        if self.phase != NativePhase::Ready
            || !self
                .asr_capabilities
                .is_some_and(|caps| caps.streaming.is_some())
            || !matches!(
                command,
                "stream_start" | "stream_push" | "stream_finish" | "stream_cancel"
            )
        {
            return Err(NativeModelError::Phase);
        }
        self.request(command, payload).await
    }

    fn silero(&self) -> bool {
        matches!(self.vendor_contract, Some(VendorWorkerContract::Silero))
    }

    fn empty_tts_ack(&self) -> bool {
        matches!(
            self.vendor_contract,
            Some(VendorWorkerContract::F5 | VendorWorkerContract::FishSpeech)
        )
    }

    async fn spawn(
        launch: NativeModelLaunch,
        arguments: Vec<OsString>,
        vendor_contract: Option<VendorWorkerContract>,
    ) -> Result<(Self, Value), NativeModelError> {
        let mut command = Command::new(&launch.executable);
        #[cfg(windows)]
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
        command
            .arg("--ipc-stdio")
            .args(arguments)
            .current_dir(&launch.model_directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let session_id = Uuid::new_v4();
        let mut child = command.spawn().inspect_err(|error| {
            tracing::warn!(target: WORKER_LOG_TARGET, %session_id,
                model = %launch.model_id, backend = launch.backend.as_str(),
                io_kind = ?error.kind(), os_code = ?error.raw_os_error(), "worker spawn failed");
        })?;
        let stderr = Arc::new(Mutex::new(WorkerStderr::default()));
        if let Some(pipe) = child.stderr.take() {
            tokio::spawn(drain_worker_stderr(pipe, Arc::clone(&stderr)));
        }
        tracing::info!(target: WORKER_LOG_TARGET, %session_id, pid = ?child.id(),
            model = %launch.model_id, backend = launch.backend.as_str(),
            speech_contract = ?launch.speech_contract_version, ipc_version = PROTOCOL_VERSION,
            executable_hash_prefix = ?&launch.executable_sha256[..8],
            "worker spawned");
        let stdin = child.stdin.take().ok_or(NativeModelError::Protocol)?;
        let stdout = child.stdout.take().ok_or(NativeModelError::Protocol)?;
        let mut process = Self {
            child,
            stdin: BufWriter::new(stdin),
            stdout: BufReader::new(stdout),
            launch,
            session_id,
            phase: NativePhase::Started,
            last_failure: None,
            vendor_contract,
            asr_capabilities: None,
            inline_asr_pcm: false,
            precompile_profiles: false,
            stderr,
        };
        let capabilities = process.request("capabilities", json!({})).await?;
        process.precompile_profiles = capabilities["precompile_profiles"] == true;
        Ok((process, capabilities))
    }

    pub(super) async fn precompile(&mut self, payload: Value) -> Result<Value, NativeModelError> {
        if self.phase != NativePhase::Ready {
            return Err(NativeModelError::Phase);
        }
        if !matches!(self.vendor_contract, Some(VendorWorkerContract::FishSpeech))
            || self.launch.backend != NativeBackend::Trt
            || !self.precompile_profiles
        {
            return Err(NativeModelError::Invalid(
                "worker does not support TensorRT profile precompilation",
            ));
        }
        self.request("precompile", payload).await
    }

    pub fn speech_capabilities(&self) -> &[NativeSpeechCapability] {
        &self.launch.speech_capabilities
    }

    pub(super) fn vendor_contract(&self) -> Option<VendorWorkerContract> {
        self.vendor_contract
    }

    pub fn snapshot(&self) -> NativeModelSnapshot {
        NativeModelSnapshot {
            model_id: self.launch.model_id.clone(),
            backend: self.launch.backend,
            session_id: self.session_id,
            phase: self.phase,
            last_failure: self.last_failure,
        }
    }

    pub fn poll_liveness(&mut self) -> NativeModelSnapshot {
        if !matches!(self.phase, NativePhase::Failed | NativePhase::Stopped) {
            match self.child.try_wait() {
                Ok(None) => (),
                exit => {
                    let (code, io_kind) = match &exit {
                        Ok(Some(status)) => (status.code(), None),
                        Err(error) => (None, Some(error.kind())),
                        _ => (None, None),
                    };
                    tracing::warn!(target: WORKER_LOG_TARGET, session_id = %self.session_id,
                        model = %self.launch.model_id, ?code, ?io_kind, "worker unavailable during liveness poll");
                    self.phase = NativePhase::Failed;
                    self.last_failure = Some(NativeFailure::Process);
                    let _ = self.child.start_kill();
                }
            }
        }
        self.snapshot()
    }

    pub(super) async fn terminate(mut self) -> Result<(), NativeModelError> {
        if self.child.try_wait()?.is_none() {
            self.child.start_kill()?;
            let deadline = Duration::from_secs(2);
            timeout(deadline, self.child.wait()).await.map_err(|_| {
                NativeModelError::Timeout {
                    operation: "terminate",
                    deadline,
                    stage: "exit",
                }
            })??;
        }
        Ok(())
    }

    pub fn process_id(&self) -> Option<u32> {
        self.child.id()
    }

    pub(super) async fn invalidate(&mut self, cause: NativeFailure) {
        self.phase = NativePhase::Failed;
        self.last_failure = Some(cause);
        let _ = self.child.start_kill();
        let _ = timeout(Duration::from_secs(2), self.child.wait()).await;
    }

    async fn request(
        &mut self,
        command: &'static str,
        payload: Value,
    ) -> Result<Value, NativeModelError> {
        if self.phase == NativePhase::Failed || self.phase == NativePhase::Stopped {
            return Err(NativeModelError::Phase);
        }
        match self.child.try_wait() {
            Ok(None) => (),
            Ok(Some(status)) => {
                tracing::warn!(target: WORKER_LOG_TARGET, session_id = %self.session_id,
                    model = %self.launch.model_id, command, exit_code = ?status.code(), "worker exited before request");
                self.invalidate(NativeFailure::Process).await;
                return Err(NativeModelError::Exited);
            }
            Err(error) => {
                tracing::warn!(target: WORKER_LOG_TARGET, session_id = %self.session_id,
                    model = %self.launch.model_id, command, io_kind = ?error.kind(), os_code = ?error.raw_os_error(),
                    "worker liveness check failed before request");
                self.invalidate(NativeFailure::Process).await;
                return Err(NativeModelError::Io(error));
            }
        }
        let speech_frame = command == "infer"
            && self.launch.speech_contract_version.is_some()
            && matches!(
                payload.get("kind").and_then(Value::as_str),
                Some("tts" | "asr")
            );
        let limit = if speech_frame {
            MAX_SPEECH_FRAME_BYTES
        } else {
            MAX_FRAME_BYTES
        };
        let deadline = worker_deadline(
            command,
            self.vendor_contract,
            self.launch.backend,
            self.launch.request_timeout,
        );
        let request_id = Uuid::new_v4();
        let started = Instant::now();
        let mut stage = "start";
        let packet_index = command
            .starts_with("stream_")
            .then(|| payload["packet_index"].as_u64())
            .flatten();
        let stream_id = command
            .starts_with("stream_")
            .then(|| {
                payload["stream_id"]
                    .as_str()
                    .and_then(|id| Uuid::parse_str(id).ok())
            })
            .flatten();
        let pcm_transport = (command == "stream_push").then_some(if self.inline_asr_pcm {
            INLINE_PCM_TRANSPORT
        } else {
            "snapshot_f32le_v1"
        });
        let markers_before = self.stderr.lock().map(|s| s.matched).unwrap_or_default();
        let span = tracing::debug_span!(target: WORKER_LOG_TARGET, "worker_request",
            session_id = %self.session_id, %request_id, model = %self.launch.model_id,
            backend = self.launch.backend.as_str(), command, ?stream_id, ?packet_index, ?pcm_transport, deadline_ms = deadline.as_millis() as u64);
        use tracing::Instrument as _;
        let mut pending = PendingExchange {
            process: self,
            completed: false,
        };
        let result = timeout(
            deadline,
            exchange(
                &mut pending.process.stdin,
                &mut pending.process.stdout,
                command,
                payload,
                limit,
                request_id,
                &mut stage,
            ),
        )
        .instrument(span)
        .await;
        pending.completed = true;
        drop(pending);
        let result = result.unwrap_or(Err(NativeModelError::Timeout {
            operation: command,
            deadline,
            stage,
        }));
        let elapsed_ms = started.elapsed().as_millis() as u64;
        match result {
            Ok(value) => {
                tracing::debug!(target: WORKER_LOG_TARGET, session_id = %self.session_id, %request_id,
                    command, elapsed_ms, ?pcm_transport, "worker request completed");
                Ok(value)
            }
            Err(error) => {
                let cause = NativeFailure::from_error(&error);
                let pre_termination_exit_code = self
                    .child
                    .try_wait()
                    .ok()
                    .flatten()
                    .and_then(|status| status.code());
                self.invalidate(cause).await;
                let termination_exit_code = self
                    .child
                    .try_wait()
                    .ok()
                    .flatten()
                    .and_then(|status| status.code());
                let (stderr_latest, stderr_failure, stderr_markers, stderr_unknown) = self
                    .stderr
                    .lock()
                    .map(|s| (s.latest, s.last_failure, s.matched, s.unknown))
                    .unwrap_or_default();
                let (io_kind, os_code) = match &error {
                    NativeModelError::Io(io) => (Some(io.kind()), io.raw_os_error()),
                    _ => (None, None),
                };
                tracing::warn!(target: WORKER_LOG_TARGET, session_id = %self.session_id, %request_id,
                    model = %self.launch.model_id, backend = self.launch.backend.as_str(), command, stage, ?stream_id, ?packet_index, ?pcm_transport,
                    deadline_ms = deadline.as_millis() as u64, elapsed_ms, ?cause, ?io_kind, ?os_code,
                    ?pre_termination_exit_code, ?termination_exit_code,
                    recent_worker_marker = ?stderr_latest, recent_worker_failure_marker = ?stderr_failure,
                    stderr_markers, stderr_markers_since_request = stderr_markers.saturating_sub(markers_before),
                    stderr_unknown, "worker request failed");
                Err(error)
            }
        }
    }

    pub async fn load(&mut self) -> Result<(), NativeModelError> {
        if self.phase != NativePhase::Started {
            return Err(NativeModelError::Phase);
        }
        let payload = if self.silero()
            || self.empty_tts_ack()
            || matches!(self.vendor_contract, Some(VendorWorkerContract::Rvc))
        {
            json!({})
        } else {
            json!({"model_id":self.launch.model_id})
        };
        let result = self.request("load", payload).await?;
        let loaded = if self.empty_tts_ack() {
            result == json!({})
        } else if self.silero() {
            result["phase"] == "loaded"
        } else {
            result["loaded"] == true
        };
        if !loaded {
            self.invalidate(NativeFailure::Protocol).await;
            return Err(NativeModelError::Protocol);
        }
        self.phase = NativePhase::Loaded;
        Ok(())
    }

    pub async fn warmup(&mut self) -> Result<(), NativeModelError> {
        if self.phase != NativePhase::Loaded {
            return Err(NativeModelError::Phase);
        }
        let result = self.request("warmup", json!({})).await?;
        let warmed = if self.empty_tts_ack() {
            result == json!({})
        } else if self.silero() {
            result["phase"] == "ready"
        } else {
            result["warm"] == true
        };
        if !warmed {
            self.invalidate(NativeFailure::Protocol).await;
            return Err(NativeModelError::Protocol);
        }
        self.phase = NativePhase::Warm;
        Ok(())
    }

    pub async fn refresh(&mut self) -> Result<NativeModelSnapshot, NativeModelError> {
        let result = self.request("status", json!({})).await?;
        if self.phase == NativePhase::Warm || self.phase == NativePhase::Ready {
            let identity_optional = matches!(
                self.vendor_contract,
                Some(VendorWorkerContract::Silero | VendorWorkerContract::FishSpeech)
            );
            let identity_key = self
                .vendor_contract
                .map_or("model_id", VendorWorkerContract::identity_key);
            if result.get("phase").and_then(Value::as_str) != Some("ready")
                || (!identity_optional
                    && result.get(identity_key).and_then(Value::as_str)
                        != Some(self.launch.model_id.as_str()))
                || (self.vendor_contract.is_some()
                    && result
                        .get("backend")
                        .is_some_and(|value| value != self.launch.backend.as_str()))
            {
                self.invalidate(NativeFailure::Protocol).await;
                return Err(NativeModelError::Protocol);
            }
            if self.phase != NativePhase::Ready {
                self.phase = NativePhase::Ready;
                tracing::info!(target: WORKER_LOG_TARGET, session_id = %self.session_id,
                    model = %self.launch.model_id, backend = self.launch.backend.as_str(), "worker ready");
            }
        }
        Ok(self.snapshot())
    }

    pub(super) async fn silero_source_speaker(
        &mut self,
        preferred: &str,
    ) -> Result<(String, u32), NativeModelError> {
        if !self.silero() || self.phase != NativePhase::Ready {
            return Err(NativeModelError::Phase);
        }
        let result = self.request("status", json!({})).await?;
        let speakers = result["speaker_names"]
            .as_array()
            .ok_or(NativeModelError::Protocol)?;
        let speaker = speakers
            .iter()
            .filter_map(Value::as_str)
            .filter(|speaker| {
                !speaker.is_empty() && speaker.len() <= 128 && !speaker.contains('\0')
            })
            .filter(|speaker| preferred.is_empty() || *speaker == preferred)
            .min_by_key(|speaker| (*speaker != "default", *speaker))
            .ok_or(NativeModelError::Protocol)?;
        let rate = result["sample_rates"]
            .as_array()
            .ok_or(NativeModelError::Protocol)?
            .iter()
            .filter_map(Value::as_u64)
            .filter(|rate| matches!(rate, 8000 | 16000 | 24000 | 48000))
            .max()
            .ok_or(NativeModelError::Protocol)?;
        Ok((speaker.to_owned(), rate as u32))
    }

    pub(super) async fn set_rvc_voice(
        &mut self,
        voice: &Path,
        index: Option<&Path>,
    ) -> Result<(), NativeModelError> {
        if !matches!(self.vendor_contract, Some(VendorWorkerContract::Rvc))
            || self.phase != NativePhase::Ready
        {
            return Err(NativeModelError::Phase);
        }
        let voice = voice.canonicalize()?;
        let index = index.map(Path::canonicalize).transpose()?;
        let payload = json!({"voice":voice,"index":index});
        let result = self.request("set_voice", payload.clone()).await?;
        if result["loaded"] != true
            || result["warm"] != false
            || result["voice"] != payload["voice"]
            || result["index"] != payload["index"]
        {
            self.invalidate(NativeFailure::Protocol).await;
            return Err(NativeModelError::Protocol);
        }
        self.phase = NativePhase::Loaded;
        self.warmup().await?;
        self.refresh().await?;
        Ok(())
    }

    pub async fn infer(&mut self, payload: Value) -> Result<Value, NativeModelError> {
        if self.phase != NativePhase::Ready {
            return Err(NativeModelError::Phase);
        }
        self.request("infer", payload).await
    }

    pub async fn unload(&mut self) -> Result<(), NativeModelError> {
        if !matches!(
            self.phase,
            NativePhase::Loaded | NativePhase::Warm | NativePhase::Ready
        ) {
            return Err(NativeModelError::Phase);
        }
        self.request("unload", json!({})).await?;
        self.phase = NativePhase::Started;
        Ok(())
    }

    pub async fn shutdown(mut self) -> Result<(), NativeModelError> {
        if matches!(
            self.poll_liveness().phase,
            NativePhase::Failed | NativePhase::Stopped
        ) {
            return self.terminate().await;
        }
        let grace = self.launch.request_timeout.min(SHUTDOWN_GRACE);
        let request_id = Uuid::new_v4();
        let mut stage = "start";
        let result = timeout(grace, async {
            exchange(
                &mut self.stdin,
                &mut self.stdout,
                "shutdown",
                json!({}),
                MAX_FRAME_BYTES,
                request_id,
                &mut stage,
            )
            .await?;
            stage = "exit";
            if self.child.wait().await?.success() {
                Ok(())
            } else {
                Err(NativeModelError::Exited)
            }
        })
        .await
        .unwrap_or(Err(NativeModelError::Timeout {
            operation: "shutdown",
            deadline: grace,
            stage: "shutdown",
        }));
        match result {
            Ok(()) => {
                self.phase = NativePhase::Stopped;
                tracing::info!(target: WORKER_LOG_TARGET, session_id = %self.session_id,
                    model = %self.launch.model_id, "worker stopped");
                Ok(())
            }
            Err(error) => {
                tracing::warn!(target: WORKER_LOG_TARGET, session_id = %self.session_id,
                    model = %self.launch.model_id, %request_id, stage, deadline_ms = grace.as_millis() as u64,
                    cause = ?NativeFailure::from_error(&error),
                    "graceful worker shutdown failed; terminating process");
                self.terminate().await
            }
        }
    }
}

#[cfg(test)]
mod stderr_diagnostics_tests {
    use super::*;

    #[test]
    fn only_complete_exact_stderr_markers_survive_fragmentation_and_oversize() {
        let mut state = WorkerStderr::default();
        state.append(b"secret\nNEUROMITA_WORKER_DIAG_V1 stream_de");
        state.append(b"code_failed\r\nNEUROMITA_WORKER_DIAG_V1 ready attacker-data\n");
        state.append(&[b'x'; 200]);
        state.append(b"\nNEUROMITA_WORKER_DIAG_V1 response_started\n");
        assert_eq!(state.latest, Some("response_started"));
        assert_eq!(state.last_failure, Some("stream_decode_failed"));
        assert_eq!((state.matched, state.unknown), (2, 3));
        assert_eq!(state.len, 0);
    }
}
