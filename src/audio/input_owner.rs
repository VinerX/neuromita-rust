//! Serializes microphone administration and recognition suspension in Core.

use super::{
    controller::{
        CaptureInput, CapturePause, SpeechCaptureConfig, SpeechCaptureError,
        SpeechSessionController, SpeechSessionStamp,
    },
    device::DeviceError,
    input_catalog::{AudioInputCatalog, AudioInputDevice},
    monitor::{MicrophoneMonitor, MonitorSnapshot},
};
use crate::settings::SettingsSnapshot;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::{
    sync::{Mutex, watch},
    task::JoinHandle,
};

use tokio_util::sync::CancellationToken;

struct SelectedDevice {
    backend: String,
    id: String,
}

impl SelectedDevice {
    fn new(snapshot: &SettingsSnapshot) -> Self {
        let asr = &snapshot.values.speech.asr;
        Self {
            backend: asr.audio_backend.clone(),
            id: asr.device_id.clone(),
        }
    }

    fn matches(&self, snapshot: &SettingsSnapshot) -> bool {
        let asr = &snapshot.values.speech.asr;
        !snapshot.closed && self.backend == asr.audio_backend && self.id == asr.device_id
    }
}

pub struct AudioInputOwner {
    lifetime: CancellationToken,
    media_root: Option<PathBuf>,
    settings: watch::Receiver<Arc<SettingsSnapshot>>,
    monitor: Arc<Mutex<MicrophoneMonitor>>,
    capture: Arc<Mutex<SpeechSessionController>>,
    operation: Arc<Mutex<()>>,
    watcher: Mutex<Option<JoinHandle<()>>>,
    updates: watch::Receiver<MonitorSnapshot>,
}

impl AudioInputOwner {
    pub(crate) fn new(
        capture: Arc<Mutex<SpeechSessionController>>,
        settings: watch::Receiver<Arc<SettingsSnapshot>>,
        media_root: Option<PathBuf>,
        lifetime: CancellationToken,
    ) -> Self {
        let monitor = MicrophoneMonitor::default();
        Self {
            lifetime,
            media_root,
            updates: monitor.observe(),
            settings,
            monitor: Arc::new(Mutex::new(monitor)),
            capture,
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

    async fn finish_test(&self, resume: bool) -> Result<(), DeviceError> {
        let mut capture = self.capture.lock().await;
        capture
            .finish_pause(
                CapturePause::MicrophoneTest,
                resume && !self.lifetime.is_cancelled(),
            )
            .await
            .map_err(|error| DeviceError::Stopped(error.to_string()))?;
        self.ensure_live()
    }

    pub async fn start_test(&self, backend: &str, identity: &str) -> Result<(), DeviceError> {
        let _operation = self.operation.lock().await;
        self.ensure_live()?;
        let initial = {
            let settings = self.settings.borrow();
            if settings.closed {
                return Err(DeviceError::Stopped("settings closed".into()));
            }
            SelectedDevice::new(&settings)
        };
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
        self.capture
            .lock()
            .await
            .pause_capture(CapturePause::MicrophoneTest)
            .await;
        if self.lifetime.is_cancelled() || !initial.matches(&self.settings.borrow()) {
            self.finish_test(false).await?;
            return Err(DeviceError::Stopped("microphone selection changed".into()));
        }
        if let Err(error) = self
            .monitor
            .lock()
            .await
            .start(backend, identity, ffmpeg.as_deref())
            .await
        {
            self.finish_test(true).await?;
            return Err(error);
        }
        if self.lifetime.is_cancelled() {
            self.monitor.lock().await.stop().await;
            return self.finish_test(false).await;
        }
        self.watch_test(initial).await;
        Ok(())
    }

    async fn watch_test(&self, initial: SelectedDevice) {
        let mut updates = self.observe();
        let mut settings = self.settings.clone();
        let monitor = self.monitor.clone();
        let lifetime = self.lifetime.clone();
        let operation = self.operation.clone();
        let capture = self.capture.clone();
        *self.watcher.lock().await = Some(tokio::spawn(async move {
            loop {
                let changed = !initial.matches(&settings.borrow_and_update());
                if changed || !updates.borrow_and_update().running {
                    let _operation = operation.lock().await;
                    if changed {
                        monitor.lock().await.stop().await;
                    }
                    let mut controller = capture.lock().await;
                    if let Err(error) = controller
                        .finish_pause(
                            CapturePause::MicrophoneTest,
                            !changed && !lifetime.is_cancelled(),
                        )
                        .await
                    {
                        tracing::error!(%error, "failed to resume recognition after microphone test");
                    }
                    break;
                }
                tokio::select! {
                    _ = lifetime.cancelled() => break,
                    changed = updates.changed() => if changed.is_err() { break; },
                    changed = settings.changed() => if changed.is_err() { break; },
                }
            }
        }));
    }

    pub(crate) fn bind_capture(
        &self,
        config: SpeechCaptureConfig,
    ) -> Result<SpeechCaptureConfig, SpeechCaptureError> {
        let settings = self.settings.borrow();
        config.bind_input(CaptureInput::new(&settings.values.speech))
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
        capture.validate_request(&config)?;
        let monitor_running = self.updates.borrow().running;
        if config.mode().game_owned() && (monitor_running || capture.testing_microphone()) {
            return Err(SpeechCaptureError::AlreadyRunning);
        }
        self.stop_watcher().await;
        self.monitor.lock().await.stop().await;
        capture
            .finish_pause(CapturePause::MicrophoneTest, false)
            .await?;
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
        capture
            .finish_pause(CapturePause::MicrophoneTest, false)
            .await?;
        let _ = capture.press(false).await;
        capture.stop().await;
        Ok(())
    }

    pub async fn stop_test(&self, resume: bool) -> Result<(), DeviceError> {
        let _operation = self.operation.lock().await;
        self.ensure_live()?;
        self.stop_watcher().await;
        self.monitor.lock().await.stop().await;
        self.finish_test(resume).await
    }
}

impl Drop for AudioInputOwner {
    fn drop(&mut self) {
        if let Some(task) = self.watcher.get_mut().take() {
            task.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::controller::{
        SpeechSessionPhase, fixture_config_with_mode, fixture_settings, start_fixture_with_config,
    };

    #[tokio::test]
    async fn microphone_test_device_change_releases_monitor_without_resuming_old_input() {
        let initial = fixture_settings();
        let (settings, updates) = watch::channel(initial.clone());
        let capture = Arc::new(Mutex::new(SpeechSessionController::default()));
        let owner = AudioInputOwner::new(capture.clone(), updates, None, CancellationToken::new());
        owner.monitor.lock().await.start_fixture("fixture");
        assert!(owner.observe().borrow().running);
        let mut controller = capture.lock().await;
        let _send = start_fixture_with_config(
            &mut controller,
            None,
            fixture_config_with_mode("continuous"),
        )
        .await;
        controller.pause_capture(CapturePause::MicrophoneTest).await;
        drop(controller);
        owner.watch_test(SelectedDevice::new(&initial)).await;
        settings.send_modify(|s| Arc::make_mut(s).values.speech.asr.device_id = "other".into());
        let task = owner.watcher.lock().await.take().unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap();
        assert!(!owner.observe().borrow().running);
        let controller = capture.lock().await;
        assert!(!controller.testing_microphone());
        assert!(!controller.has_pending_capture());
        assert_eq!(controller.snapshot().phase, SpeechSessionPhase::Stopped);
    }

    #[tokio::test]
    async fn microphone_test_stop_respects_pending_reconfiguration_and_discard() {
        for resume in [true, false] {
            let capture = Arc::new(Mutex::new(SpeechSessionController::default()));
            let (_settings, updates) = watch::channel(fixture_settings());
            let owner =
                AudioInputOwner::new(capture.clone(), updates, None, CancellationToken::new());
            let mut controller = capture.lock().await;
            let _send = start_fixture_with_config(
                &mut controller,
                None,
                fixture_config_with_mode("continuous"),
            )
            .await;
            controller
                .pause_capture(CapturePause::Reconfiguration)
                .await;
            controller.pause_capture(CapturePause::MicrophoneTest).await;
            drop(controller);

            owner.stop_test(resume).await.unwrap();
            let mut controller = capture.lock().await;
            assert_eq!(controller.snapshot().phase, SpeechSessionPhase::Stopped);
            assert_eq!(controller.has_pending_capture(), resume);
            controller
                .finish_pause(CapturePause::Reconfiguration, true)
                .await
                .unwrap();
            let expected = if resume {
                SpeechSessionPhase::Listening
            } else {
                SpeechSessionPhase::Stopped
            };
            assert_eq!(controller.snapshot().phase, expected);
            controller.stop().await;
        }
    }
}
