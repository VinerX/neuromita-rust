//! Unity's action-based Beat Sync protocol. Unlike GameCommand, the request ID
//! is opaque and must round-trip without UUID normalization.
use super::{ConnectionLease, GameBeatService};
use crate::music::{
    BeatBackend, BeatTimeline,
    runtime::{BeatRuntime, MusicJob},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{io, sync::Arc};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Deserialize)]
pub(super) struct Request {
    #[serde(default)]
    request_id: String,
    #[serde(default)]
    track_name: String,
    #[serde(default)]
    audio_path: String,
    stream: Option<bool>,
    min_confidence: Option<f32>,
}

impl Request {
    fn job(&self, backend: BeatBackend) -> MusicJob<'_> {
        MusicJob {
            request_id: self.request_id.trim(),
            track_name: self.track_name.trim(),
            audio_path: self.audio_path.trim(),
            stream: self.stream.unwrap_or(true),
            // Python treats an explicit zero like an omitted threshold.
            min_confidence: self.min_confidence.filter(|v| *v != 0.0).unwrap_or(0.2),
            enabled: true,
            backend,
        }
    }

    fn frame(&self, kind: &str, extra: Value) -> Value {
        let mut body = extra;
        body["request_id"] = json!(self.request_id.trim());
        body["track_name"] = json!(self.track_name.trim());
        body["audio_path"] = json!(self.audio_path.trim());
        json!({"type":kind, "body":body})
    }

    fn error(&self, reason: impl ToString) -> Value {
        self.frame("music_beats_error", json!({"error":reason.to_string()}))
    }
}

pub(super) async fn handle(
    request: Request,
    beats: Option<&Arc<GameBeatService>>,
    lease: &ConnectionLease,
    tx: &mpsc::Sender<Value>,
) -> io::Result<()> {
    let stop = &lease.stop;
    if stop.is_cancelled() {
        return Ok(());
    }
    let reject = |reason: &str| send(tx, stop, request.error(reason));
    if lease.session.is_none() {
        return reject("Unity game hello is required").await;
    }
    let Some(service) = beats else {
        return reject("Beat Sync is not configured").await;
    };
    let settings = match service.settings() {
        Ok(settings) if settings.enabled => settings,
        Ok(_) => return reject("BEAT_SYNC_ENABLED is OFF").await,
        Err(error) => return reject(&error.to_string()).await,
    };
    if request.audio_path.trim().is_empty() {
        return reject("audio_path is required").await;
    }
    if request
        .min_confidence
        .is_some_and(|v| !(0.0..=1.0).contains(&v))
    {
        return reject("min_confidence must be within [0,1]").await;
    }
    let Ok(permit) = service.permits.clone().try_acquire_owned() else {
        return reject("Beat Sync is busy").await;
    };
    let service = Arc::clone(service);
    let tx = tx.clone();
    let stop = stop.child_token();
    tokio::spawn(async move {
        let _permit = permit;
        let started = request.frame(
            "music_beats_job_started",
            json!({"stream":request.stream.unwrap_or(true)}),
        );
        if send(&tx, &stop, started).await.is_err() || stop.is_cancelled() {
            return;
        }
        let result = analyze(&request, &service, &settings, &stop).await;
        if stop.is_cancelled() {
            return;
        }
        let frames = match result {
            Ok(frames) if !service.changed(&settings) => frames,
            Ok(_) => vec![request.error("Beat settings changed")],
            Err(reason) => vec![request.error(reason)],
        };
        for frame in frames {
            if send(&tx, &stop, frame).await.is_err() {
                break;
            }
        }
    });
    Ok(())
}

async fn send(tx: &mpsc::Sender<Value>, stop: &CancellationToken, frame: Value) -> io::Result<()> {
    tokio::select! {
        biased;
        _ = stop.cancelled() => Ok(()),
        result = tx.send(frame) => result.map_err(io::Error::other),
    }
}

async fn analyze(
    request: &Request,
    service: &Arc<GameBeatService>,
    settings: &crate::settings::BeatSettings,
    stop: &CancellationToken,
) -> Result<Vec<Value>, String> {
    let reader = Arc::clone(service);
    let expected = settings.clone();
    let path = request.audio_path.trim().to_owned();
    let cancel = stop.clone();
    let (backend, bytes) = tokio::task::spawn_blocking(move || {
        let root = GameBeatService::root(&expected).map_err(|e| e.to_string())?;
        let source = GameBeatService::resolve_source(&root, &path).map_err(|e| e.to_string())?;
        if cancel.is_cancelled() || reader.changed(&expected) {
            return Err("Beat analysis cancelled".to_owned());
        }
        let bytes = BeatRuntime::read_source(&source).map_err(|e| e.to_string())?;
        Ok((reader.backend(BeatBackend::Auto), bytes))
    })
    .await
    .map_err(|e| e.to_string())??;
    if stop.is_cancelled() || service.changed(settings) {
        return Err("Beat analysis cancelled".into());
    }
    let job = request.job(backend);
    if backend == BeatBackend::BeatThis {
        let timeline = service
            .analyze_beat_this(bytes, job.min_confidence, stop, settings)
            .await?;
        return Ok(frames(&job, timeline));
    }
    let worker = Arc::clone(service);
    let expected = settings.clone();
    let cancel = stop.clone();
    let request = request.clone();
    tokio::task::spawn_blocking(move || {
        let job = request.job(backend);
        let outcome = worker
            .runtime
            .analyze(&bytes, &job, &|| {
                cancel.is_cancelled() || worker.changed(&expected)
            })
            .map_err(|e| e.to_string())?;
        Ok(frames(&job, outcome.timeline))
    })
    .await
    .map_err(|e| e.to_string())?
}

fn frames(job: &MusicJob<'_>, timeline: BeatTimeline) -> Vec<Value> {
    let mut frames = Vec::new();
    BeatRuntime::emit_timeline(job, timeline, |frame| frames.push(frame));
    frames
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_link::GameBeatConfig;
    use std::{fs, path::PathBuf, time::Duration};
    use uuid::Uuid;

    struct Fixture {
        root: PathBuf,
        service: Arc<GameBeatService>,
        lease: ConnectionLease,
    }

    impl Fixture {
        fn new(enabled: bool) -> Self {
            let root = std::env::temp_dir().join(format!("unity-beats-{}", Uuid::new_v4()));
            fs::create_dir(&root).unwrap();
            let media_root = root.join("music");
            fs::create_dir(&media_root).unwrap();
            let service = GameBeatService::new(GameBeatConfig {
                media_root,
                cache_root: root.join("cache"),
                enabled,
            })
            .unwrap();
            Self {
                root,
                service: Arc::new(service),
                lease: ConnectionLease {
                    sessions: Arc::default(),
                    connection: Uuid::new_v4(),
                    session: Some(Uuid::new_v4()),
                    stop: CancellationToken::new(),
                },
            }
        }

        fn wire(&self) -> Value {
            json!({
                "action":"get_music_beats", "track_name":"Ритм",
                "audio_path":self.root.join("music").join("pulse.wav"),
                "request_id":"0123456789abcdef0123456789abcdef", "context":{}
            })
        }

        async fn collect(&self, wire: Value) -> Vec<Value> {
            let (tx, mut rx) = mpsc::channel(1);
            let request = serde_json::from_value(wire.clone()).unwrap();
            handle(request, Some(&self.service), &self.lease, &tx)
                .await
                .unwrap();
            drop(tx);
            let mut messages = Vec::new();
            while let Some(frame) = tokio::time::timeout(Duration::from_secs(5), rx.recv())
                .await
                .unwrap()
            {
                for key in ["audio_path", "track_name", "request_id"] {
                    assert_eq!(frame["body"][key], wire[key]);
                }
                messages.push(frame);
            }
            messages
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn pulses() -> Vec<u8> {
        let rate = 16_000_u32;
        let size = rate * 2 * 2;
        let mut wav = b"RIFF".to_vec();
        wav.extend((36 + size).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16_u32.to_le_bytes());
        wav.extend(1_u16.to_le_bytes());
        wav.extend(1_u16.to_le_bytes());
        wav.extend(rate.to_le_bytes());
        wav.extend((rate * 2).to_le_bytes());
        wav.extend(2_u16.to_le_bytes());
        wav.extend(16_u16.to_le_bytes());
        wav.extend(b"data");
        wav.extend(size.to_le_bytes());
        for i in 0..rate * 2 {
            let sample: i16 = if (i % (rate / 2)) / (rate / 100) == 25 {
                if i < rate / 2 { 10_000 } else { 20_000 }
            } else {
                0
            };
            wav.extend(sample.to_le_bytes());
        }
        wav
    }

    #[tokio::test]
    async fn unity_default_stream_reads_pcm_and_filters_cached_timeline_for_non_stream() {
        let fixture = Fixture::new(true);
        fs::write(fixture.root.join("music/pulse.wav"), pulses()).unwrap();
        let mut request = fixture.wire();
        let frames = fixture.collect(request.clone()).await;
        assert_eq!(frames.len(), 3);
        assert_eq!(frames[0]["type"], "music_beats_job_started");
        assert_eq!(frames[0]["body"]["stream"], true);
        assert_eq!(frames[1]["type"], "music_beats_chunk");
        let chunk = &frames[1]["body"];
        assert_eq!(chunk["chunk_index"], 0);
        assert_eq!(chunk["chunks_total"], 1);
        assert_eq!(chunk["progress"], 1.0);
        let beats = chunk["beats"].as_array().unwrap();
        assert_eq!(beats.len(), 4);
        for (i, beat) in beats.iter().enumerate() {
            assert_eq!(beat["time"], 0.25 + 0.5 * i as f64);
            assert_eq!(beat["confidence"], if i == 0 { 0.5 } else { 1.0 });
        }
        assert_eq!(frames[2]["type"], "music_beats_ready");
        let ready = &frames[2]["body"];
        assert!(ready.get("beats").is_none());
        assert_eq!(ready["beats_count"], 4);
        assert_eq!(ready["duration"], 2.0);
        assert_eq!(ready["bpm_estimate"], 120.0);
        assert_eq!(ready["method"], "dsp_energy_onset_v1");
        assert_eq!(fixture.service.runtime.cache.stats().unwrap().entries, 1);

        request["request_id"] = json!("req_1");
        request["audio_path"] = json!("pulse.wav");
        request["stream"] = json!(false);
        request["min_confidence"] = json!(0.75);
        let frames = fixture.collect(request).await;
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0]["body"]["stream"], false);
        assert_eq!(frames[1]["type"], "music_beats_ready");
        assert_eq!(frames[1]["body"]["beats"], json!(&beats[1..]));
        assert_eq!(frames[1]["body"]["beats_count"], 3);
        assert_eq!(fixture.service.runtime.cache.stats().unwrap().entries, 1);
    }

    #[tokio::test]
    async fn rejects_invalid_media_and_escape_without_populating_cache() {
        let fixture = Fixture::new(true);
        fs::write(fixture.root.join("outside.wav"), pulses()).unwrap();
        fs::write(fixture.root.join("music/broken.wav"), b"broken").unwrap();
        fs::write(fixture.root.join("music/wrong.mp3"), pulses()).unwrap();
        for path in ["../outside.wav", "broken.wav", "wrong.mp3", "missing.wav"] {
            let mut request = fixture.wire();
            request["audio_path"] = json!(path);
            let frames = fixture.collect(request).await;
            assert_eq!(frames.len(), 2);
            assert_eq!(frames[0]["type"], "music_beats_job_started");
            assert_eq!(frames[1]["type"], "music_beats_error");
            assert!(!frames[1]["body"]["error"].as_str().unwrap().is_empty());
        }
        assert_eq!(fixture.service.runtime.cache.stats().unwrap().entries, 0);
    }

    #[tokio::test]
    async fn disconnect_releases_shared_capacity_even_with_a_full_output_queue() {
        let fixture = Fixture::new(true);
        let permits = &fixture.service.permits;
        let capacity = permits.available_permits() as u32;
        let (tx, mut rx) = mpsc::channel(1);
        tx.send(Value::Null).await.unwrap();
        let request = serde_json::from_value(fixture.wire()).unwrap();
        handle(request, Some(&fixture.service), &fixture.lease, &tx)
            .await
            .unwrap();
        assert_eq!(permits.available_permits(), capacity as usize - 1);
        let remaining = permits.try_acquire_many(capacity - 1).unwrap();
        let frames = fixture.collect(fixture.wire()).await;
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0]["body"]["error"], "Beat Sync is busy");
        drop(remaining);
        fixture.lease.stop.cancel();
        drop(tx);
        let _all = tokio::time::timeout(Duration::from_secs(2), permits.acquire_many(capacity))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(rx.recv().await, Some(Value::Null));
        assert_eq!(rx.recv().await, None);
    }

    #[tokio::test]
    async fn admission_errors_have_no_started_or_ready_and_disconnect_sends_nothing() {
        let off = Fixture::new(false);
        let frames = off.collect(off.wire()).await;
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0]["type"], "music_beats_error");
        assert_eq!(frames[0]["body"]["error"], "BEAT_SYNC_ENABLED is OFF");

        let mut fixture = Fixture::new(true);
        for (field, invalid) in [("audio_path", json!("")), ("min_confidence", json!(1.1))] {
            let mut request = fixture.wire();
            request[field] = invalid;
            let frames = fixture.collect(request).await;
            assert_eq!(frames.len(), 1);
            assert_eq!(frames[0]["type"], "music_beats_error");
        }
        fixture.lease.session = None;
        let frames = fixture.collect(fixture.wire()).await;
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0]["body"]["error"], "Unity game hello is required");
        fixture.lease.stop.cancel();
        assert!(fixture.collect(fixture.wire()).await.is_empty());
    }
}
