//! Core-owned, cancellable microphone loopback. Audio is bounded and never persisted.

use super::{
    device::{AudioCapture, CaptureBackend, DeviceError, FfmpegCapture},
    dsp::{Meter, MonitorGain},
    native::NativeMonitorCapture,
    output_buffer::{Consumer, Producer, Resampler, ring},
};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::{
    path::Path,
    sync::{Arc, Mutex},
};
use tokio::{sync::watch, task::JoinHandle};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MonitorSnapshot {
    pub running: bool,
    pub level: u8,
    pub peak: u8,
    pub device: String,
    pub error: Option<String>,
}

enum MonitorSource {
    Native(NativeMonitorCapture),
    Ffmpeg(Box<FfmpegCapture>),
}

impl MonitorSource {
    fn start(backend: &str, identity: &str, ffmpeg: Option<&Path>) -> Result<Self, DeviceError> {
        match CaptureBackend::from_name(backend)? {
            CaptureBackend::Native => {
                NativeMonitorCapture::start(backend, identity).map(Self::Native)
            }
            backend => FfmpegCapture::start(
                ffmpeg
                    .ok_or_else(|| DeviceError::Invalid("FFmpeg is unavailable".into()))?
                    .to_owned(),
                backend,
                identity,
            )
            .map(Box::new)
            .map(Self::Ffmpeg),
        }
    }

    fn sample_rate(&self) -> u32 {
        match self {
            Self::Native(source) => source.sample_rate(),
            Self::Ffmpeg(_) => super::vad::SAMPLE_RATE_HZ,
        }
    }

    async fn next_samples(&mut self) -> Result<Option<Vec<i16>>, DeviceError> {
        match self {
            Self::Native(source) => source.next_samples().await,
            Self::Ffmpeg(source) => Ok(source.next_frame().await?.map(|frame| frame.to_vec())),
        }
    }
}

pub struct MicrophoneMonitor {
    updates: watch::Sender<MonitorSnapshot>,
    active: Option<(CancellationToken, JoinHandle<()>)>,
}

impl Default for MicrophoneMonitor {
    fn default() -> Self {
        Self {
            updates: watch::channel(MonitorSnapshot::default()).0,
            active: None,
        }
    }
}

impl MicrophoneMonitor {
    #[cfg(test)]
    pub(crate) fn start_fixture(&mut self, device: &str) {
        assert!(self.active.is_none());
        let stop = CancellationToken::new();
        let cancelled = stop.clone();
        let updates = self.updates.clone();
        updates.send_replace(MonitorSnapshot {
            running: true,
            device: device.into(),
            ..Default::default()
        });
        self.active = Some((
            stop,
            tokio::spawn(async move {
                cancelled.cancelled().await;
                updates.send_replace(MonitorSnapshot::default());
            }),
        ));
    }

    pub fn observe(&self) -> watch::Receiver<MonitorSnapshot> {
        self.updates.subscribe()
    }

    pub async fn start(
        &mut self,
        backend: &str,
        identity: &str,
        ffmpeg: Option<&Path>,
    ) -> Result<(), DeviceError> {
        self.stop().await;
        let setup = MonitorSource::start(backend, identity, ffmpeg).and_then(|capture| {
            NativeOutput::start_with_buffer(capture.sample_rate(), true)
                .map(|output| (capture, output))
        });
        let (mut capture, mut output) = match setup {
            Ok(value) => value,
            Err(error) => {
                self.updates.send_replace(MonitorSnapshot {
                    error: Some(error.to_string()),
                    ..Default::default()
                });
                return Err(error);
            }
        };
        let stop = CancellationToken::new();
        let cancelled = stop.clone();
        let updates = self.updates.clone();
        let device = identity.to_owned();
        updates.send_replace(MonitorSnapshot {
            running: true,
            device: device.clone(),
            ..Default::default()
        });
        let task = tokio::spawn(async move {
            let rate = capture.sample_rate();
            let mut meter = Meter::new(rate);
            let mut gain = MonitorGain::default();
            let result: Result<(), DeviceError> = async {
                loop {
                    tokio::select! {
                        _ = cancelled.cancelled() => return Ok(()),
                        samples = capture.next_samples() => {
                            let mut samples = samples?.ok_or_else(|| DeviceError::Stopped("microphone stream ended".into()))?;
                            output.check()?;
                            if let Some((level, peak)) = meter.observe(&samples) {
                                updates.send_replace(MonitorSnapshot { running: true, device: device.clone(), level, peak, error: None });
                            }
                            gain.apply(&mut samples, rate);
                            output.write(&samples);
                        }
                    }
                }
            }.await;
            updates.send_replace(MonitorSnapshot {
                device,
                error: result.err().map(|error| error.to_string()),
                ..Default::default()
            });
        });
        self.active = Some((stop, task));
        Ok(())
    }

    pub async fn stop(&mut self) {
        if let Some((stop, task)) = self.active.take() {
            stop.cancel();
            let _ = task.await;
        }
    }
}

impl Drop for MicrophoneMonitor {
    fn drop(&mut self) {
        if let Some((stop, task)) = self.active.take() {
            stop.cancel();
            task.abort();
        }
    }
}

pub struct NativeOutput {
    _stream: cpal::Stream,
    queue: Producer,
    resampler: Resampler,
    failure: Arc<Mutex<Option<String>>>,
    capacity: usize,
}

pub struct NativePlayback;

impl super::device::AudioPlayback for NativePlayback {
    fn play<'a>(
        &'a self,
        audio: crate::voice::AudioArtifact,
        stop: CancellationToken,
    ) -> super::device::DeviceFuture<'a, ()> {
        Box::pin(async move {
            let (rate, samples) = pcm_wave(&audio.bytes)?;
            let mut output = NativeOutput::start(rate)?;
            for chunk in samples.chunks(256) {
                loop {
                    if stop.is_cancelled() {
                        return Ok(());
                    }
                    output.check()?;
                    if output.queue.free() >= output.resampler.capacity_for(chunk.len()) {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
                output.write(chunk);
            }
            loop {
                if stop.is_cancelled() {
                    return Ok(());
                }
                output.check()?;
                if output.queue.free() >= output.resampler.capacity_for(1) {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            output.finish();
            loop {
                if stop.is_cancelled() {
                    return Ok(());
                }
                output.check()?;
                if output.queue.free() == output.capacity {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            tokio::select! {
                _ = stop.cancelled() => {},
                _ = tokio::time::sleep(std::time::Duration::from_millis(50)) => {},
            }
            Ok(())
        })
    }
}

fn pcm_wave(bytes: &[u8]) -> Result<(u32, Vec<i16>), DeviceError> {
    if bytes.len() < 44 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(DeviceError::UnsupportedFormat);
    }
    let mut format = None;
    let mut data = None;
    let mut offset = 12usize;
    while offset + 8 <= bytes.len() {
        let length = u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().unwrap()) as usize;
        let start = offset + 8;
        let end = start
            .checked_add(length)
            .filter(|end| *end <= bytes.len())
            .ok_or(DeviceError::UnsupportedFormat)?;
        match &bytes[offset..offset + 4] {
            b"fmt " if length >= 16 => {
                let encoding = u16::from_le_bytes(bytes[start..start + 2].try_into().unwrap());
                let channels =
                    u16::from_le_bytes(bytes[start + 2..start + 4].try_into().unwrap()) as usize;
                let rate = u32::from_le_bytes(bytes[start + 4..start + 8].try_into().unwrap());
                let bits = u16::from_le_bytes(bytes[start + 14..start + 16].try_into().unwrap());
                if encoding != 1
                    || bits != 16
                    || channels == 0
                    || !(8_000..=192_000).contains(&rate)
                {
                    return Err(DeviceError::UnsupportedFormat);
                }
                format = Some((rate, channels));
            }
            b"data" => data = Some(&bytes[start..end]),
            _ => {}
        }
        offset = end + length % 2;
    }
    let (rate, channels) = format.ok_or(DeviceError::UnsupportedFormat)?;
    let data = data.ok_or(DeviceError::UnsupportedFormat)?;
    if data.len() % (channels * 2) != 0 {
        return Err(DeviceError::UnsupportedFormat);
    }
    let samples = data
        .chunks_exact(channels * 2)
        .map(|frame| {
            (frame
                .as_chunks::<2>()
                .0
                .iter()
                .map(|sample| i64::from(i16::from_le_bytes([sample[0], sample[1]])))
                .sum::<i64>()
                / channels as i64) as i16
        })
        .collect();
    Ok((rate, samples))
}

impl NativeOutput {
    /// Loopback follows the OS default output; input selection is always explicit.
    pub fn start(source_rate: u32) -> Result<Self, DeviceError> {
        Self::start_with_buffer(source_rate, false)
    }

    fn start_with_buffer(source_rate: u32, monitoring: bool) -> Result<Self, DeviceError> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or_else(|| DeviceError::Invalid("no system output device".into()))?;
        let config = device
            .default_output_config()
            .map_err(|error| DeviceError::Invalid(error.to_string()))?;
        let target_rate = config.sample_rate();
        if source_rate == 0 || target_rate == 0 || config.channels() == 0 {
            return Err(DeviceError::Invalid("invalid output stream format".into()));
        }
        let capacity = target_rate as usize / 5;
        let prebuffer = if monitoring {
            target_rate as usize / 25
        } else {
            0
        };
        let (queue, consumer) = ring(capacity);
        let failure = Arc::new(Mutex::new(None));
        let stream = match config.sample_format() {
            cpal::SampleFormat::F32 => output::<f32>(
                &device,
                &config.into(),
                consumer,
                failure.clone(),
                prebuffer,
            ),
            cpal::SampleFormat::I16 => output::<i16>(
                &device,
                &config.into(),
                consumer,
                failure.clone(),
                prebuffer,
            ),
            cpal::SampleFormat::I32 => output::<i32>(
                &device,
                &config.into(),
                consumer,
                failure.clone(),
                prebuffer,
            ),
            cpal::SampleFormat::U16 => output::<u16>(
                &device,
                &config.into(),
                consumer,
                failure.clone(),
                prebuffer,
            ),
            cpal::SampleFormat::I8 => output::<i8>(
                &device,
                &config.into(),
                consumer,
                failure.clone(),
                prebuffer,
            ),
            cpal::SampleFormat::I24 => output::<cpal::I24>(
                &device,
                &config.into(),
                consumer,
                failure.clone(),
                prebuffer,
            ),
            cpal::SampleFormat::I64 => output::<i64>(
                &device,
                &config.into(),
                consumer,
                failure.clone(),
                prebuffer,
            ),
            cpal::SampleFormat::U8 => output::<u8>(
                &device,
                &config.into(),
                consumer,
                failure.clone(),
                prebuffer,
            ),
            cpal::SampleFormat::U24 => output::<cpal::U24>(
                &device,
                &config.into(),
                consumer,
                failure.clone(),
                prebuffer,
            ),
            cpal::SampleFormat::U32 => output::<u32>(
                &device,
                &config.into(),
                consumer,
                failure.clone(),
                prebuffer,
            ),
            cpal::SampleFormat::U64 => output::<u64>(
                &device,
                &config.into(),
                consumer,
                failure.clone(),
                prebuffer,
            ),
            cpal::SampleFormat::F64 => output::<f64>(
                &device,
                &config.into(),
                consumer,
                failure.clone(),
                prebuffer,
            ),
            format => {
                return Err(DeviceError::Invalid(format!(
                    "unsupported output sample format: {format}"
                )));
            }
        }
        .map_err(|error| DeviceError::Invalid(error.to_string()))?;
        stream
            .play()
            .map_err(|error| DeviceError::Invalid(error.to_string()))?;
        Ok(Self {
            _stream: stream,
            queue,
            resampler: Resampler::new(source_rate, target_rate),
            failure,
            capacity,
        })
    }

    pub fn write(&mut self, samples: &[i16]) {
        for &sample in samples {
            self.resampler.push(sample, |sample| {
                self.queue.push(sample);
            });
        }
    }

    fn finish(&mut self) {
        self.resampler.finish(|sample| {
            self.queue.push(sample);
        });
    }

    pub fn check(&self) -> Result<(), DeviceError> {
        if let Some(error) = self
            .failure
            .lock()
            .map_err(|_| DeviceError::Stopped("output state poisoned".into()))?
            .clone()
        {
            return Err(DeviceError::Stopped(error));
        }
        Ok(())
    }
}

fn output<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    mut queue: Consumer,
    failure: Arc<Mutex<Option<String>>>,
    prebuffer: usize,
) -> Result<cpal::Stream, cpal::BuildStreamError>
where
    T: cpal::SizedSample + cpal::FromSample<f32>,
{
    let channels = usize::from(config.channels);
    let mut priming = prebuffer > 0;
    device.build_output_stream(
        config,
        move |data: &mut [T], _| {
            if priming && queue.available() >= prebuffer {
                priming = false;
            }
            for frame in data.chunks_exact_mut(channels) {
                let sample = if priming {
                    0.0
                } else if let Some(sample) = queue.pop() {
                    f32::from(sample) / 32768.0
                } else {
                    priming = prebuffer > 0;
                    0.0
                };
                frame.fill(T::from_sample(sample));
            }
        },
        move |error| {
            if let Ok(mut failure) = failure.lock() {
                *failure = Some(error.to_string());
            }
        },
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn invalid_selection_is_observable_and_does_not_start_recording() {
        let mut monitor = MicrophoneMonitor::default();
        let mut updates = monitor.observe();
        assert!(!updates.borrow().running);
        assert!(
            monitor
                .start("missing backend", "missing device", None)
                .await
                .is_err()
        );
        updates.changed().await.unwrap();
        assert!(!updates.borrow().running);
        assert!(updates.borrow().error.is_some());
        monitor.stop().await;
    }

    #[test]
    fn playback_reads_pcm_and_rejects_truncated_chunks() {
        let wave = crate::audio::segment::SpeechSegment {
            samples: vec![123; 512],
        }
        .as_wav()
        .unwrap();
        let (rate, samples) = pcm_wave(&wave).unwrap();
        assert_eq!(rate, 16_000);
        assert_eq!(samples, vec![123; 512]);
        assert!(pcm_wave(&wave[..wave.len() - 1]).is_err());
        assert!(pcm_wave(b"invalid").is_err());
    }
}
