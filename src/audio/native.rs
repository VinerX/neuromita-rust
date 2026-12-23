//! Native device identities and bounded PCM16 capture. OS streams own their callbacks.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use tokio::sync::{mpsc, watch};

use super::{
    device::{AudioCapture, DeviceError, DeviceFuture},
    dsp::{MicrophoneMixer, pcm16},
    input_catalog::AudioInputDevice,
    vad::{FRAME_SAMPLES, MonoPcm16Frame, SAMPLE_RATE_HZ},
};

fn error(value: impl std::fmt::Display) -> DeviceError {
    DeviceError::Invalid(value.to_string())
}

pub fn discover() -> Result<Vec<AudioInputDevice>, DeviceError> {
    let mut devices = Vec::new();
    for id in cpal::available_hosts() {
        let found = (|| {
            let host = cpal::host_from_id(id).map_err(error)?;
            for device in host.input_devices().map_err(error)? {
                let (Ok(description), Ok(identity)) = (device.description(), device.id()) else {
                    continue;
                };
                devices.push(AudioInputDevice {
                    id: identity.to_string(),
                    name: description
                        .extended()
                        .first()
                        .map_or_else(|| description.name().to_owned(), Clone::clone),
                    backend: id.name().to_owned(),
                });
            }
            Ok::<_, DeviceError>(())
        })();
        if let Err(problem) = found {
            tracing::warn!(backend = id.name(), %problem, "audio host discovery failed");
        }
    }
    Ok(devices)
}

fn selected(backend: &str, identity: &str) -> Result<cpal::Device, DeviceError> {
    let id = cpal::available_hosts()
        .into_iter()
        .find(|id| id.name() == backend)
        .ok_or_else(|| error(format!("audio backend unavailable: {backend}")))?;
    cpal::host_from_id(id)
        .map_err(error)?
        .input_devices()
        .map_err(error)?
        .find(|device| device.id().is_ok_and(|id| id.to_string() == identity))
        .ok_or_else(|| error("selected microphone is no longer available"))
}

struct CaptureFrames<T> {
    samples: mpsc::Receiver<T>,
    failure: watch::Receiver<Option<String>>,
}

impl<T> CaptureFrames<T> {
    async fn next(&mut self) -> Result<Option<T>, DeviceError> {
        tokio::select! {
            biased;
            error = self.failure.wait_for(Option::is_some) => match error {
                Ok(error) => Err(DeviceError::Stopped(error.as_ref().expect("waited for an error").clone())),
                Err(_) => Err(DeviceError::Stopped("microphone stream closed".into())),
            },
            frame = self.samples.recv() => frame.map(Some).ok_or_else(|| DeviceError::Stopped("microphone stream closed".into())),
        }
    }
}

fn fail_input(failure: &watch::Sender<Option<String>>, error: String) {
    failure.send_if_modified(|previous| {
        if previous.is_some() {
            return false;
        }
        *previous = Some(error);
        true
    });
}

pub struct NativeCapture {
    _stream: cpal::Stream,
    receive: CaptureFrames<MonoPcm16Frame>,
}

impl NativeCapture {
    pub fn start(backend: &str, identity: &str) -> Result<Self, DeviceError> {
        let device = selected(backend, identity)?;
        let config = device.default_input_config().map_err(error)?;
        if config.channels() == 0 || config.sample_rate() == 0 {
            return Err(error("invalid microphone stream format"));
        }
        let (send, samples) = mpsc::channel(64);
        let (fail, failure) = watch::channel(None);
        let receive = CaptureFrames { samples, failure };
        let stream = match config.sample_format() {
            cpal::SampleFormat::F32 => input::<f32>(&device, &config.into(), send, fail),
            cpal::SampleFormat::I16 => input::<i16>(&device, &config.into(), send, fail),
            cpal::SampleFormat::I32 => input::<i32>(&device, &config.into(), send, fail),
            cpal::SampleFormat::U16 => input::<u16>(&device, &config.into(), send, fail),
            cpal::SampleFormat::I8 => input::<i8>(&device, &config.into(), send, fail),
            cpal::SampleFormat::I24 => input::<cpal::I24>(&device, &config.into(), send, fail),
            cpal::SampleFormat::I64 => input::<i64>(&device, &config.into(), send, fail),
            cpal::SampleFormat::U8 => input::<u8>(&device, &config.into(), send, fail),
            cpal::SampleFormat::U24 => input::<cpal::U24>(&device, &config.into(), send, fail),
            cpal::SampleFormat::U32 => input::<u32>(&device, &config.into(), send, fail),
            cpal::SampleFormat::U64 => input::<u64>(&device, &config.into(), send, fail),
            cpal::SampleFormat::F64 => input::<f64>(&device, &config.into(), send, fail),
            format => {
                return Err(error(format!(
                    "unsupported capture sample format: {format}"
                )));
            }
        }?;
        stream.play().map_err(error)?;
        Ok(Self {
            _stream: stream,
            receive,
        })
    }
}

impl AudioCapture for NativeCapture {
    fn next_frame(&mut self) -> DeviceFuture<'_, Option<MonoPcm16Frame>> {
        Box::pin(self.receive.next())
    }
}

/// Captures microphone samples at the device's native rate for audible monitoring.
/// Recognition uses `NativeCapture` and its separate 16 kHz conversion path.
pub struct NativeMonitorCapture {
    _stream: cpal::Stream,
    sample_rate: u32,
    receive: CaptureFrames<Vec<i16>>,
}

impl NativeMonitorCapture {
    pub fn start(backend: &str, identity: &str) -> Result<Self, DeviceError> {
        let device = selected(backend, identity)?;
        let config = device.default_input_config().map_err(error)?;
        if config.channels() == 0 || config.sample_rate() == 0 {
            return Err(error("invalid microphone stream format"));
        }
        let sample_rate = config.sample_rate();
        let (send, samples) = mpsc::channel(32);
        let (fail, failure) = watch::channel(None);
        let receive = CaptureFrames { samples, failure };
        let stream = match config.sample_format() {
            cpal::SampleFormat::F32 => monitor_input::<f32>(&device, &config.into(), send, fail),
            cpal::SampleFormat::I16 => monitor_input::<i16>(&device, &config.into(), send, fail),
            cpal::SampleFormat::I32 => monitor_input::<i32>(&device, &config.into(), send, fail),
            cpal::SampleFormat::U16 => monitor_input::<u16>(&device, &config.into(), send, fail),
            cpal::SampleFormat::I8 => monitor_input::<i8>(&device, &config.into(), send, fail),
            cpal::SampleFormat::I24 => {
                monitor_input::<cpal::I24>(&device, &config.into(), send, fail)
            }
            cpal::SampleFormat::I64 => monitor_input::<i64>(&device, &config.into(), send, fail),
            cpal::SampleFormat::U8 => monitor_input::<u8>(&device, &config.into(), send, fail),
            cpal::SampleFormat::U24 => {
                monitor_input::<cpal::U24>(&device, &config.into(), send, fail)
            }
            cpal::SampleFormat::U32 => monitor_input::<u32>(&device, &config.into(), send, fail),
            cpal::SampleFormat::U64 => monitor_input::<u64>(&device, &config.into(), send, fail),
            cpal::SampleFormat::F64 => monitor_input::<f64>(&device, &config.into(), send, fail),
            format => {
                return Err(error(format!(
                    "unsupported capture sample format: {format}"
                )));
            }
        }?;
        stream.play().map_err(error)?;
        Ok(Self {
            _stream: stream,
            sample_rate,
            receive,
        })
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub async fn next_samples(&mut self) -> Result<Option<Vec<i16>>, DeviceError> {
        self.receive.next().await
    }
}

fn monitor_input<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    send: mpsc::Sender<Vec<i16>>,
    failure: watch::Sender<Option<String>>,
) -> Result<cpal::Stream, DeviceError>
where
    T: cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    let channels = usize::from(config.channels);
    let mut mixer = MicrophoneMixer::new(channels);
    let stream_failure = failure.clone();
    let mut overloaded = false;
    device
        .build_input_stream(
            config,
            move |data: &[T], _| {
                if overloaded {
                    return;
                }
                let mut samples = Vec::with_capacity(data.len() / channels);
                mixer.mix(data, |mono| samples.push(pcm16(mono)));
                if !samples.is_empty() && send.try_send(samples).is_err() {
                    overloaded = true;
                    fail_input(&failure, "microphone monitor consumer is too slow".into());
                }
            },
            move |problem| {
                fail_input(&stream_failure, problem.to_string());
            },
            None,
        )
        .map_err(error)
}

struct Converter {
    rate: u32,
    weight: u32,
    sum: f64,
    frame: MonoPcm16Frame,
    filled: usize,
}

impl Converter {
    fn new(rate: u32) -> Self {
        Self {
            rate,
            weight: 0,
            sum: 0.0,
            frame: [0; FRAME_SAMPLES],
            filled: 0,
        }
    }

    fn push(&mut self, mono: f32, mut emit: impl FnMut(MonoPcm16Frame)) {
        let mut remaining = SAMPLE_RATE_HZ;
        while remaining > 0 {
            let part = remaining.min(self.rate - self.weight);
            self.sum += f64::from(mono) * f64::from(part);
            self.weight += part;
            remaining -= part;
            if self.weight == self.rate {
                self.frame[self.filled] = ((self.sum / f64::from(self.rate)).clamp(-1.0, 1.0)
                    * f64::from(i16::MAX))
                .round() as i16;
                self.sum = 0.0;
                self.weight = 0;
                self.filled += 1;
                if self.filled == FRAME_SAMPLES {
                    emit(self.frame);
                    self.filled = 0;
                }
            }
        }
    }
}

fn input<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    send: mpsc::Sender<MonoPcm16Frame>,
    failure: watch::Sender<Option<String>>,
) -> Result<cpal::Stream, DeviceError>
where
    T: cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    let channels = usize::from(config.channels);
    let mut mixer = MicrophoneMixer::new(channels);
    let mut converter = Converter::new(config.sample_rate);
    let stream_failure = failure.clone();
    let mut overloaded = false;
    device
        .build_input_stream(
            config,
            move |data: &[T], _| {
                mixer.mix(data, |mono| {
                    converter.push(mono, |frame| {
                        if !overloaded && send.try_send(frame).is_err() {
                            overloaded = true;
                            fail_input(
                                &failure,
                                "microphone consumer is too slow; audio was lost".into(),
                            );
                        }
                    });
                });
            },
            move |problem| {
                fail_input(&stream_failure, problem.to_string());
            },
            None,
        )
        .map_err(error)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn conversion_preserves_duration_and_dc_at_device_rates() {
        for rate in [16_000, 44_100, 48_000, 96_000] {
            let mut converter = Converter::new(rate);
            let mut frames = Vec::new();
            for _ in 0..rate {
                converter.push(0.25, |frame| frames.push(frame));
            }
            assert_eq!(frames.len(), 62);
            assert!(
                frames
                    .iter()
                    .flatten()
                    .all(|sample| (*sample - 8192).abs() <= 1)
            );
            assert_eq!(converter.filled, 128);
        }
    }
    #[test]
    fn missing_backend_is_an_error() {
        assert!(NativeCapture::start("nonexistent backend", "missing").is_err());
    }
}

#[cfg(test)]
mod capture_failure_tests {
    use super::*;

    #[tokio::test]
    async fn disconnect_takes_precedence_over_a_full_pcm_queue() {
        let (send, samples) = mpsc::channel(1);
        let (failure, receive) = watch::channel(None);
        let mut capture = CaptureFrames {
            samples,
            failure: receive,
        };
        send.try_send([0; FRAME_SAMPLES]).unwrap();
        fail_input(&failure, "device disconnected".into());
        fail_input(&failure, "later error".into());

        let result = capture.next().await;
        assert!(
            matches!(result, Err(DeviceError::Stopped(error)) if error == "device disconnected")
        );
    }
}
