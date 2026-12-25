//! Serializes microphone administration and recognition suspension in Core.

use super::{
    controller::{
        SpeechCaptureConfig, SpeechCaptureError, SpeechSessionController, SpeechSessionStamp,
        SuspendedCapture,
    },
    device::DeviceError,
    input_catalog::{AudioInputCatalog, AudioInputDevice},
    monitor::{MicrophoneMonitor, MonitorSnapshot},
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::{
    sync::{Mutex, watch},
    task::JoinHandle,
};

use tokio_util::sync::CancellationToken;

pub struct AudioInputOwner {
    lifetime: CancellationToken,
    media_root: Option<PathBuf>,
    monitor: Mutex<MicrophoneMonitor>,
    capture: Arc<Mutex<SpeechSessionController>>,
    suspended: Arc<Mutex<Option<SuspendedCapture>>>,
    operation: Arc<Mutex<()>>,
    watcher: Mutex<Option<JoinHandle<()>>>,
    updates: watch::Receiver<MonitorSnapshot>,
}

impl AudioInputOwner {
    pub(crate) fn new(
        capture: Arc<Mutex<SpeechSessionController>>,
        media_root: Option<PathBuf>,
        lifetime: CancellationToken,
    ) -> Self {
        let monitor = MicrophoneMonitor::default();
        Self {
            lifetime,
            media_root,
            updates: monitor.observe(),
            monitor: Mutex::new(monitor),
            capture,
            suspended: Arc::new(Mutex::new(None)),
            operation: Arc::new(Mutex::new(())),
            watcher: Mutex::new(None),
        }
    }

    fn ensure_live(&self) -> Result<(), DeviceError> {
        if self.lifetime.is_cancelled() {
            Err(DeviceError::Stopped(
                "application audio owner stopped".into(),
            ))
        } else {
            Ok(())
        }
    }

    pub fn ffmpeg(&self) -> Option<PathBuf> {
        AudioInputCatalog::media_binary(self.media_root.as_deref(), "NEUROMITA_FFMPEG", "ffmpeg")
    }

    pub fn ffplay(&self) -> Option<PathBuf> {
        AudioInputCatalog::media_binary(self.media_root.as_deref(), "NEUROMITA_FFPLAY", "ffplay")
    }

    pub async fn devices(
        &self,
        ffmpeg: Option<&Path>,
    ) -> Result<Vec<AudioInputDevice>, DeviceError> {
        self.ensure_live()?;
        let managed = self.ffmpeg();
        let devices = AudioInputCatalog::discover(ffmpeg.or(managed.as_deref())).await?;
        self.ensure_live()?;
        Ok(devices)
    }

    pub fn observe(&self) -> watch::Receiver<MonitorSnapshot> {
        self.updates.clone()
    }

    async fn stop_watcher(&self) {
        if let Some(task) = self.watcher.lock().await.take() {
            task.abort();
            let _ = task.await;
        }
    }

    async fn restore(&self) -> Result<(), DeviceError> {
        if self.lifetime.is_cancelled() {
            self.suspended.lock().await.take();
            return self.ensure_live();
        }
        if let Some(session) = self.suspended.lock().await.take() {
            self.capture
                .lock()
                .await
                .resume(session)
                .await
                .map_err(|error| DeviceError::Stopped(error.to_string()))?;
        }
        Ok(())
    }

    pub async fn start_test(&self, backend: &str, identity: &str) -> Result<(), DeviceError> {
        let _operation = self.operation.lock().await;
        self.ensure_live()?;
        let ffmpeg = self.ffmpeg();
        if !self
            .devices(ffmpeg.as_deref())
            .await?
            .iter()
            .any(|device| device.backend == backend && device.id == identity)
        {
            return Err(DeviceError::Invalid(
                "selected microphone is unavailable for this backend".into(),
            ));
        }
        self.stop_watcher().await;
        self.monitor.lock().await.stop().await;
        if let Some(session) = self.capture.lock().await.suspend().await {
            *self.suspended.lock().await = Some(session);
        }
        self.ensure_live()?;
        if let Err(error) = self
            .monitor
            .lock()
            .await
            .start(backend, identity, ffmpeg.as_deref())
            .await
        {
            self.restore().await?;
            return Err(error);
        }
        if self.lifetime.is_cancelled() {
            self.monitor.lock().await.stop().await;
            self.suspended.lock().await.take();
            return self.ensure_live();
        }
        let mut updates = self.observe();
        let lifetime = self.lifetime.clone();
        let operation = self.operation.clone();
        let suspended = self.suspended.clone();
        let capture = self.capture.clone();
        *self.watcher.lock().await = Some(tokio::spawn(async move {
            loop {
                if !updates.borrow_and_update().running {
                    let _operation = operation.lock().await;
                    if let Some(session) = suspended.lock().await.take()
                        && !lifetime.is_cancelled()
                        && let Err(error) = capture.lock().await.resume(session).await
                    {
                        tracing::error!(%error, "failed to resume recognition after microphone test");
                    }
                    break;
                }
                tokio::select! {
                    _ = lifetime.cancelled() => break,
                    changed = updates.changed() => if changed.is_err() { break; },
                }
            }
        }));
        Ok(())
    }

    pub async fn start_capture(
        &self,
        handler: super::session::SpeechInputHandler,
        stop: CancellationToken,
        config: SpeechCaptureConfig,
    ) -> Result<(), SpeechCaptureError> {
        self.start_capture_at(handler, stop, config, None, None)
            .await
            .map(|_| ())
    }

    pub(crate) async fn start_capture_at(
        &self,
        handler: super::session::SpeechInputHandler,
        stop: CancellationToken,
        config: SpeechCaptureConfig,
        expected: Option<SpeechSessionStamp>,
        hold: Option<uuid::Uuid>,
    ) -> Result<SpeechSessionStamp, SpeechCaptureError> {
        let _operation = self.operation.lock().await;
        if self.lifetime.is_cancelled() || stop.is_cancelled() {
            return Err(SpeechCaptureError::Stopped);
        }
        let mut capture = self.capture.lock().await;
        if let Some(expected) = expected {
            capture.require_stamp(expected).await?;
        }
        let monitor_running = self.updates.borrow().running;
        if config.mode().game_owned() && (monitor_running || self.suspended.lock().await.is_some())
        {
            return Err(SpeechCaptureError::AlreadyRunning);
        }
        self.stop_watcher().await;
        self.monitor.lock().await.stop().await;
        self.suspended.lock().await.take();
        if self.lifetime.is_cancelled() || stop.is_cancelled() {
            return Err(SpeechCaptureError::Stopped);
        }
        capture.start_with_hold(handler, stop, config, hold).await?;
        Ok(capture.observation().stamp())
    }

    pub async fn stop_capture(&self) {
        let _ = self.stop_capture_at(None).await;
    }

    pub(crate) async fn stop_capture_at(
        &self,
        expected: Option<SpeechSessionStamp>,
    ) -> Result<(), SpeechCaptureError> {
        let _operation = self.operation.lock().await;
        let mut capture = self.capture.lock().await;
        if let Some(expected) = expected {
            capture.require_stamp(expected).await?;
        }
        self.stop_watcher().await;
        self.monitor.lock().await.stop().await;
        self.suspended.lock().await.take();
        let _ = capture.press(false).await;
        capture.stop().await;
        Ok(())
    }

    pub async fn stop_test(&self, resume: bool) -> Result<(), DeviceError> {
        let _operation = self.operation.lock().await;
        self.ensure_live()?;
        self.stop_watcher().await;
        self.monitor.lock().await.stop().await;
        if resume {
            self.restore().await?;
        } else {
            self.suspended.lock().await.take();
        }
        Ok(())
    }
}

impl Drop for AudioInputOwner {
    fn drop(&mut self) {
        if let Some(task) = self.watcher.get_mut().take() {
            task.abort();
        }
    }
}
