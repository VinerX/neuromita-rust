use serde_json::{Value, json};
use tokio::sync::{Mutex, watch};

use crate::voice::{AudioArtifact, AudioFormat};

use super::{
    native_model::NativeModelSnapshot,
    native_revisions::NativeRevisionChoice,
    native_service::NativeSynthesisRequest,
    native_speech::{NativeSpeechKind, valid_wav},
    native_worker_package::IndexedWorkerSession,
    native_workflow::NativeServiceWorkerSnapshot,
    service_workers::WorkerClaim,
    speech::Transcript,
    voice_set::{ReferenceKind, ResolvedAudioReference},
};

pub(super) use crate::settings::speech_input::TtsInference;

#[test]
fn tts_inference_restores_actor_pitch_and_model_parameters_after_restart() {
    use crate::{
        ai_runtime::AiService::Tts,
        identity::CharacterId::{Crazy, Kind},
        settings::{
            AppSettings, InferenceParameter, SileroVoice, SpeechModelReference, WorkerInferenceEdit,
        },
    };
    let mut profile = AppSettings::initial_profile();
    let ru = SpeechModelReference::rust("v5_ru", "silero-tts");
    let en = SpeechModelReference::rust("v3_en", "silero-tts");
    let f5 = SpeechModelReference::rust("f5_tts_ru", "f5-tts");
    let voice = SileroVoice {
        speaker: "aidar".into(),
        pitch: -6,
    };
    profile
        .worker_inference
        .edit(
            "silero-tts",
            "v5_ru",
            WorkerInferenceEdit::SileroVoice(Kind, voice.clone()),
        )
        .unwrap();
    profile.speech.select_model(Tts, Some(ru.clone())).unwrap();
    let resolve = |profile: &AppSettings| TtsInference::resolve(profile, Some(Kind)).unwrap();
    assert_eq!(resolve(&profile).pitch(), 0);
    profile.speech.set_rvc_enabled(&ru, true).unwrap();
    assert_eq!(resolve(&profile), TtsInference::Silero(voice.clone()));
    profile
        .worker_inference
        .edit(
            "silero-tts",
            "v5_ru",
            WorkerInferenceEdit::SileroVoice(
                Crazy,
                SileroVoice {
                    speaker: "baya".into(),
                    pitch: 7,
                },
            ),
        )
        .unwrap();
    assert_eq!(resolve(&profile), TtsInference::Silero(voice.clone()));
    profile.speech.select_model(Tts, Some(en.clone())).unwrap();
    profile.speech.tts.local_language = "en".into();
    let english = resolve(&profile);
    assert!(
        matches!(&english, TtsInference::Silero(v) if v.speaker.starts_with("en_") && v.pitch == 0)
    );
    profile.speech.select_model(Tts, Some(f5.clone())).unwrap();
    for (field, value) in [
        (InferenceParameter::Steps, 24),
        (InferenceParameter::Seed, 81),
    ] {
        profile
            .worker_inference
            .edit(
                "f5-tts",
                "f5_tts_ru",
                WorkerInferenceEdit::Parameter(field, value),
            )
            .unwrap();
    }
    let mut loaded: AppSettings =
        serde_json::from_slice(&serde_json::to_vec(&profile).unwrap()).unwrap();
    assert_eq!(
        resolve(&loaded),
        TtsInference::Diffusion {
            steps: 24,
            seed: 81
        }
    );
    loaded.speech.select_model(Tts, Some(ru)).unwrap();
    assert_eq!(loaded.speech.tts.local_language, "ru");
    assert_eq!(resolve(&loaded), TtsInference::Silero(voice));
    loaded.speech.select_model(Tts, Some(en)).unwrap();
    assert_eq!(loaded.speech.tts.local_language, "en");
    assert_eq!(resolve(&loaded), english);
    loaded.speech.select_model(Tts, Some(f5)).unwrap();
    assert_eq!(
        resolve(&loaded),
        TtsInference::Diffusion {
            steps: 24,
            seed: 81
        }
    );
}

pub(super) struct IndexedSpeechSession {
    worker: Mutex<Option<IndexedWorkerSession>>,
    choice: NativeRevisionChoice,
    family: String,
    asr_capabilities: Option<super::speech::AsrCapabilities>,
    observed: watch::Sender<NativeModelSnapshot>,
    recovery: std::sync::Mutex<Option<super::runtime_status::RecoveryAttempts>>,
    _claim: WorkerClaim,
}

/// One admitted recovery holds the ASR transition gate. An abandoned future
/// records that the attempt started but cannot claim a terminal failure.
pub(super) struct AsrRecoveryAttempt<'a> {
    recovery: &'a std::sync::Mutex<Option<super::runtime_status::RecoveryAttempts>>,
    generation: uuid::Uuid,
    replacement: Option<uuid::Uuid>,
    failed: bool,
}

fn begin_asr_recovery(
    recovery: &std::sync::Mutex<Option<super::runtime_status::RecoveryAttempts>>,
    generation: uuid::Uuid,
) -> AsrRecoveryAttempt<'_> {
    *recovery.lock().expect("speech recovery poisoned") =
        Some(super::runtime_status::RecoveryAttempts {
            generation,
            attempted: 1,
            maximum: crate::audio::session::STREAM_RECOVERY_ATTEMPT_LIMIT,
            exhausted: false,
        });
    AsrRecoveryAttempt {
        recovery,
        generation,
        replacement: None,
        failed: false,
    }
}

impl AsrRecoveryAttempt<'_> {
    pub fn recovered_with(&mut self, generation: uuid::Uuid) {
        self.replacement = Some(generation);
    }

    pub fn failed(&mut self) {
        self.failed = true;
    }
}

impl Drop for AsrRecoveryAttempt<'_> {
    fn drop(&mut self) {
        let mut value = self.recovery.lock().expect("speech recovery poisoned");
        if let Some(attempt) = value
            .as_mut()
            .filter(|attempt| attempt.generation == self.generation)
        {
            if let Some(generation) = self.replacement {
                attempt.generation = generation;
            } else if self.failed {
                attempt.exhausted = true;
            }
        }
    }
}

#[cfg(test)]
#[test]
fn observed_asr_recovery_is_fenced_to_the_admitted_generation_and_replacement() {
    let metric = std::sync::Mutex::new(None);
    let initial = uuid::Uuid::new_v4();
    let next = uuid::Uuid::new_v4();
    assert!(metric.lock().unwrap().is_none());
    {
        let mut attempt = begin_asr_recovery(&metric, initial);
        let status = metric.lock().unwrap().clone().unwrap();
        assert_eq!(
            (
                status.generation,
                status.attempted,
                status.maximum,
                status.exhausted
            ),
            (initial, 1, 1, false)
        );
        attempt.recovered_with(next);
    }
    let status = metric.lock().unwrap().clone().unwrap();
    assert_eq!(
        (
            status.generation,
            status.attempted,
            status.maximum,
            status.exhausted
        ),
        (next, 1, 1, false)
    );
    let mut stale = begin_asr_recovery(&metric, initial);
    stale.failed();
    let cancelled = begin_asr_recovery(&metric, next);
    drop(stale);
    drop(cancelled);
    assert!(!metric.lock().unwrap().as_ref().unwrap().exhausted);
    let mut current = begin_asr_recovery(&metric, next);
    current.failed();
    drop(current);
    let status = metric.lock().unwrap().clone().unwrap();
    assert_eq!(
        (
            status.generation,
            status.attempted,
            status.maximum,
            status.exhausted
        ),
        (next, 1, 1, true)
    );
}

impl IndexedSpeechSession {
    pub fn new(
        worker: IndexedWorkerSession,
        choice: NativeRevisionChoice,
        family: String,
        claim: WorkerClaim,
    ) -> Self {
        Self {
            observed: watch::channel(worker.snapshot()).0,
            recovery: std::sync::Mutex::new(None),
            asr_capabilities: worker.asr_capabilities(),
            worker: Mutex::new(Some(worker)),
            choice,
            family,
            _claim: claim,
        }
    }

    pub fn snapshot(&self, service: NativeSpeechKind) -> NativeServiceWorkerSnapshot {
        if let Ok(mut guard) = self.worker.try_lock()
            && let Some(worker) = guard.as_mut()
        {
            self.observed.send_replace(worker.poll_liveness());
        }
        let worker = self.observed.borrow().clone();
        let recovery = self
            .recovery
            .lock()
            .expect("speech recovery poisoned")
            .as_ref()
            .filter(|attempt| attempt.generation == worker.session_id)
            .cloned();
        NativeServiceWorkerSnapshot {
            service,
            choice: self.choice.clone(),
            worker: Some(worker),
            recovery,
        }
    }

    pub fn check(&self, model_id: &str, worker_id: &str) -> Result<(), String> {
        if self.choice.model_id != model_id || self.family != worker_id {
            return Err("Indexed speech selection differs from the active model".into());
        }
        Ok(())
    }

    pub async fn stop(&self) -> Result<(), String> {
        if let Some(worker) = self.worker.lock().await.take() {
            worker.stop().await.map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    pub fn begin_asr_recovery(&self) -> AsrRecoveryAttempt<'_> {
        let generation = self.observed.borrow().session_id;
        begin_asr_recovery(&self.recovery, generation)
    }

    pub async fn replace_asr_worker(
        &self,
        replacement: IndexedWorkerSession,
    ) -> Result<(), String> {
        if replacement.asr_capabilities() != self.asr_capabilities {
            replacement
                .stop()
                .await
                .map_err(|error| error.to_string())?;
            return Err("ASR worker capabilities changed during recovery".into());
        }
        let mut guard = self.worker.lock().await;
        if let Some(old) = guard.take() {
            // The bad process was already invalidated by the transport path.
            // A shutdown error must not prevent installing a healthy replacement.
            let _ = old.stop().await;
        }
        self.observed.send_replace(replacement.snapshot());
        *guard = Some(replacement);
        Ok(())
    }

    pub fn family(&self) -> &str {
        &self.family
    }

    pub fn reference_kind(&self) -> Option<ReferenceKind> {
        super::voice_set::VoiceRequirements::for_package(&self.family, false)
            .and_then(|requirements| requirements.reference)
    }

    pub fn requires_conversion(&self, enabled: bool) -> bool {
        super::voice_set::VoiceRequirements::for_package(&self.family, enabled)
            .is_some_and(|requirements| requirements.rvc)
    }

    pub async fn synthesize(
        &self,
        request: NativeSynthesisRequest<'_>,
        reference: Option<ResolvedAudioReference>,
        inference: &TtsInference,
    ) -> Result<AudioArtifact, String> {
        self.check(request.model_id, request.source_key)?;
        if request.text.is_empty()
            || request.text.len() > 16_384
            || request.text.contains('\0')
            || request.volume_percent > 100
        {
            return Err("TTS requires valid text and volume".into());
        }
        let mut guard = self.worker.lock().await;
        let worker = guard.as_mut().ok_or("Indexed TTS worker stopped")?;
        let (result, sample_rate, version, output) = match inference {
            TtsInference::Silero(voice) => {
                let (speaker, rate) = worker.silero_source_speaker(&voice.speaker).await?;
                let payload = json!({"silero_version":1,"input":{"kind":"text","text":request.text},"speaker":speaker,"sample_rate":rate});
                (worker.infer(payload).await, rate, "silero_version", "audio")
            }
            TtsInference::Fish { .. } | TtsInference::Diffusion { .. } => {
                let reference = reference.ok_or("VoiceSet reference audio is missing")?;
                let mut payload = json!({"tts_version":1,"text":request.text,"reference_text":reference.transcript});
                let rate = match inference {
                    TtsInference::Fish { token_limit } => {
                        payload["max_new_tokens"] = json!(token_limit);
                        44100
                    }
                    TtsInference::Diffusion { steps, seed } => {
                        payload["steps"] = json!(steps);
                        payload["seed"] = json!(seed);
                        24000
                    }
                    TtsInference::Silero(_) => unreachable!(),
                };
                (
                    worker.infer_wav(payload, "reference", &reference.wav).await,
                    rate,
                    "tts_version",
                    "output",
                )
            }
        };
        self.observed.send_replace(worker.snapshot());
        let result = result?;
        if result[version] != 1 || result["sample_rate_hz"] != sample_rate {
            return Err("Invalid native TTS output descriptor".into());
        }
        let wav = worker.read_output(&result[output])?;
        if !valid_wav(&wav, sample_rate) {
            return Err("Invalid native TTS WAV output".into());
        }
        scale_volume(
            AudioArtifact {
                format: AudioFormat::Wave,
                bytes: wav.into(),
            },
            request.volume_percent,
        )
    }

    pub fn asr_capabilities(&self) -> Option<super::speech::AsrCapabilities> {
        self.asr_capabilities
    }

    pub async fn transcribe_stream(
        &self,
        model_id: &str,
        revision: &str,
        mut input: tokio::sync::mpsc::Receiver<super::speech::AsrStreamInput>,
        partial: &watch::Sender<String>,
        stop: &tokio_util::sync::CancellationToken,
    ) -> Result<Transcript, crate::audio::session::SpeechSessionError> {
        use super::speech::AsrStreamInput;
        use crate::audio::session::SpeechSessionError as Error;
        fn transport(error: super::native_model::NativeModelError) -> Error {
            use super::native_model::NativeModelError as Native;
            match error {
                Native::Timeout { .. }
                | Native::Io(_)
                | Native::Exited
                | Native::Protocol
                | Native::Phase => Error::asr_transport(error),
                other => Error::Asr(other.to_string()),
            }
        }
        self.check(model_id, revision).map_err(Error::Asr)?;
        let capability = self
            .asr_capabilities
            .and_then(|caps| caps.streaming)
            .ok_or_else(|| Error::Asr("Selected ASR worker does not advertise streaming".into()))?;
        let mut guard = self.worker.lock().await;
        let worker = guard
            .as_mut()
            .ok_or_else(|| Error::asr_transport(super::native_model::NativeModelError::Phase))?;
        if stop.is_cancelled() {
            return Err(Error::Asr("ASR streaming cancelled".into()));
        }
        let start = match worker
            .asr_stream_command(
                "stream_start",
                json!({"gigaam_version":1,"word_timestamps":false}),
            )
            .await
        {
            Ok(start) => start,
            Err(error) => {
                self.observed.send_replace(worker.snapshot());
                return Err(transport(error));
            }
        };
        let id = start["stream_id"]
            .as_str()
            .and_then(|id| uuid::Uuid::parse_str(id).ok());
        let Some(id) = id.filter(|_| start["next_packet_index"] == 0) else {
            worker.invalidate_asr_stream().await;
            self.observed.send_replace(worker.snapshot());
            return Err(Error::asr_transport(
                super::native_model::NativeModelError::Protocol,
            ));
        };
        let mut sequence = 0u64;
        let mut samples = 0usize;
        let mut text = String::new();
        let result = async {
            loop {
                let event = tokio::select! { biased; _ = stop.cancelled() => Some(AsrStreamInput::Cancel), event = input.recv() => event };
                match event {
                    Some(AsrStreamInput::Samples(pcm)) => {
                        if pcm.is_empty() || pcm.len() > capability.max_packet_samples || samples.saturating_add(pcm.len()) > capability.max_utterance_samples { return Err(Error::Asr("Invalid ASR PCM packet length".into())); }
                        samples += pcm.len();
                        let reply = worker.asr_stream_packet(json!({"stream_id":id,"packet_index":sequence}), &pcm).await.map_err(transport)?;
                        append_stream_reply(&reply, id, sequence, samples, false, &mut text).map_err(|_| Error::asr_transport(super::native_model::NativeModelError::Protocol))?;
                        sequence += 1;
                        partial.send_replace(text.clone());
                    }
                    Some(AsrStreamInput::Finish) => {
                        let reply = worker.asr_stream_command("stream_finish", json!({"stream_id":id,"packet_index":sequence})).await.map_err(transport)?;
                        append_stream_reply(&reply, id, sequence, samples, true, &mut text).map_err(|_| Error::asr_transport(super::native_model::NativeModelError::Protocol))?;
                        partial.send_replace(text.clone());
                        return Ok(Transcript { text, language: None });
                    }
                    Some(AsrStreamInput::Cancel) | None => return Err(Error::Asr("ASR streaming cancelled".into())),
                }
            }
        }.await;
        if matches!(result, Err(Error::AsrTransport(_))) {
            if worker.snapshot().phase != super::native_model::NativePhase::Failed {
                worker.invalidate_asr_stream().await;
            }
        } else if result.is_err()
            && tokio::time::timeout(
                std::time::Duration::from_secs(2),
                worker.asr_stream_command("stream_cancel", json!({"stream_id":id})),
            )
            .await
            .map_or(true, |result| result.is_err())
        {
            worker.invalidate_asr_stream().await;
        }
        self.observed.send_replace(worker.snapshot());
        result
    }

    pub async fn transcribe(
        &self,
        model_id: &str,
        revision: &str,
        wav: &[u8],
        language: &str,
    ) -> Result<Transcript, String> {
        self.check(model_id, revision)?;
        if wav.len() > 8 * 1024 * 1024 || crate::audio::wave::mono_pcm16(wav, 16_000).is_err() {
            return Err("Indexed ASR requires 16 kHz PCM WAV".into());
        }
        let (payload, actual_language) = match self.family.as_str() {
            "whisper" => (json!({"asr_version":1,"language":language}), None),
            "gigaam-v3" if matches!(language, "auto" | "ru") => {
                (json!({"gigaam_version":1,"kind":"asr"}), Some("ru"))
            }
            _ => {
                return Err(
                    "The installed ASR model does not support the requested language".into(),
                );
            }
        };
        let mut guard = self.worker.lock().await;
        let worker = guard.as_mut().ok_or("Indexed ASR worker stopped")?;
        let result = worker.infer_wav(payload, "input", wav).await;
        self.observed.send_replace(worker.snapshot());
        let result = result?;
        let text = result["text"]
            .as_str()
            .filter(|text| text.len() <= 65_536 && !text.contains('\0'))
            .ok_or("Invalid indexed ASR transcript")?;
        let language = actual_language
            .or_else(|| result.get("language").and_then(Value::as_str))
            .map(str::to_owned);
        Ok(Transcript {
            text: text.into(),
            language,
        })
    }
}

fn append_stream_reply(
    reply: &Value,
    id: uuid::Uuid,
    sequence: u64,
    samples: usize,
    finished: bool,
    text: &mut String,
) -> Result<(), String> {
    if reply["gigaam_version"] != 1
        || reply["stream_id"]
            .as_str()
            .and_then(|id| uuid::Uuid::parse_str(id).ok())
            != Some(id)
        || reply["packet_index"].as_u64() != Some(sequence)
        || reply["accepted_samples"].as_u64() != Some(samples as u64)
        || reply["finished"].as_bool() != Some(finished)
    {
        return Err("Invalid ASR stream packet response".into());
    }
    let heads = &reply["heads"];
    let delta = heads
        .get("e2e")
        .or_else(|| heads.get("single"))
        .and_then(|head| head["text"].as_str())
        .ok_or("Missing ASR publication delta")?;
    if delta.contains('\0') || text.len().saturating_add(delta.len()) > 65_536 {
        return Err("Invalid ASR publication delta".into());
    }
    text.push_str(delta);
    Ok(())
}

pub(super) fn scale_volume(audio: AudioArtifact, volume: u8) -> Result<AudioArtifact, String> {
    if volume > 100
        || audio.format != AudioFormat::Wave
        || !audio.bytes.get(24..28).is_some_and(|rate| {
            valid_wav(&audio.bytes, u32::from_le_bytes(rate.try_into().unwrap()))
        })
    {
        return Err("Invalid PCM WAV or volume".into());
    }
    if volume == 100 {
        return Ok(audio);
    }
    let mut wav = audio.bytes.to_vec();
    for sample in wav[44..].as_chunks_mut::<2>().0 {
        let pcm = i32::from(i16::from_le_bytes(*sample));
        let pcm = (pcm * i32::from(volume) / 100) as i16;
        sample.copy_from_slice(&pcm.to_le_bytes());
    }
    Ok(AudioArtifact {
        format: AudioFormat::Wave,
        bytes: wav.into(),
    })
}
