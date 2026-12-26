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
use crate::settings::{AsrDeviceSnapshot, SettingsOwner, SettingsSnapshot};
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
    settings: watch::Receiver<Arc<SettingsSnapshot>>,
    device: watch::Receiver<AsrDeviceSnapshot>,
    monitor: Arc<Mutex<MicrophoneMonitor>>,
    capture: Arc<Mutex<SpeechSessionController>>,
    operation: Arc<Mutex<Option<AsrDeviceSnapshot>>>,
    watcher: Mutex<Option<JoinHandle<()>>>,
    updates: watch::Receiver<MonitorSnapshot>,
}

impl AudioInputOwner {
    pub(crate) fn new(
        capture: Arc<Mutex<SpeechSessionController>>,
        settings: &SettingsOwner,
        media_root: Option<PathBuf>,
        lifetime: CancellationToken,
    ) -> Self {
        let monitor = MicrophoneMonitor::default();
        Self {
            lifetime,
            media_root,
            updates: monitor.observe(),
            settings: settings.subscribe(),
            device: settings.observe_asr_device(),
            monitor: Arc::new(Mutex::new(monitor)),
            capture,
            operation: Arc::new(Mutex::new(None)),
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

    async fn finish_test(
        &self,
        selection: &AsrDeviceSnapshot,
        resume: bool,
    ) -> Result<(), DeviceError> {
        let mut capture = self.capture.lock().await;
        let resume = resume && !self.lifetime.is_cancelled() && selection == &*self.device.borrow();
        capture
            .finish_pause(CapturePause::MicrophoneTest, resume)
            .await
            .map_err(|error| DeviceError::Stopped(error.to_string()))?;
        self.ensure_live()
    }

    pub async fn start_test(&self, backend: &str, identity: &str) -> Result<(), DeviceError> {
        self.ensure_live()?;
        let initial = self.device.borrow().clone();
        if initial.closed {
            return Err(DeviceError::Stopped("settings closed".into()));
        }
        if initial.audio_backend != backend || initial.device_id != identity {
            return Err(DeviceError::Invalid("microphone selection changed".into()));
        }
        let mut operation = self.operation.lock().await;
        if operation.is_some() {
            return Err(DeviceError::Invalid(
                "microphone test already running".into(),
            ));
        }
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
        self.ensure_live()?;
        self.stop_watcher().await;
        let mut capture = self.capture.lock().await;
        if capture.game_owned() {
            return Err(DeviceError::Invalid(
                "microphone is in use by the game".into(),
            ));
        }
        if initial != *self.device.borrow() {
            return Err(DeviceError::Stopped("microphone selection changed".into()));
        }
        capture.pause_capture(CapturePause::MicrophoneTest).await;
        drop(capture);
        if self.lifetime.is_cancelled() || initial != *self.device.borrow() {
            self.finish_test(&initial, false).await?;
            return Err(DeviceError::Stopped("microphone selection changed".into()));
        }
        if let Err(error) = self
            .monitor
            .lock()
            .await
            .start(backend, identity, ffmpeg.as_deref())
            .await
        {
            self.finish_test(&initial, true).await?;
            return Err(error);
        }
        if self.lifetime.is_cancelled() || initial != *self.device.borrow() {
            self.monitor.lock().await.stop().await;
            self.finish_test(&initial, false).await?;
            return Err(DeviceError::Stopped("microphone selection changed".into()));
        }
        *operation = Some(initial);
        self.watch_test().await;
        Ok(())
    }

    async fn watch_test(&self) {
        let mut updates = self.observe();
        let mut device = self.device.clone();
        let monitor = self.monitor.clone();
        let lifetime = self.lifetime.clone();
        let operation = self.operation.clone();
        let capture = self.capture.clone();
        *self.watcher.lock().await = Some(tokio::spawn(async move {
            let mut live = true;
            loop {
                let mut operation = operation.lock().await;
                let Some(selection) = operation.as_ref() else {
                    return;
                };
                let current =
                    live && !lifetime.is_cancelled() && selection == &*device.borrow_and_update();
                if !current || !updates.borrow_and_update().running {
                    monitor.lock().await.stop().await;
                    let mut controller = capture.lock().await;
                    let resume =
                        current && !lifetime.is_cancelled() && selection == &*device.borrow();
                    *operation = None;
                    if let Err(error) = controller
                        .finish_pause(CapturePause::MicrophoneTest, resume)
                        .await
                    {
                        tracing::error!(%error, "failed to resume recognition after microphone test");
                    }
                    return;
                }
                drop(operation);
                live = tokio::select! {
                    _ = lifetime.cancelled() => false,
                    stopped = updates.wait_for(|status| !status.running) => stopped.is_ok(),
                    changed = device.changed() => changed.is_ok(),
                };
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
        let mut operation = self.operation.lock().await;
        if self.lifetime.is_cancelled() || stop.is_cancelled() {
            return Err(SpeechCaptureError::Stopped);
        }
        let mut capture = self.capture.lock().await;
        if let Some(expected) = expected {
            capture.require_stamp(expected).await?;
        }
        capture.validate_request(&config)?;
        config.mode().validate_hold(hold)?;
        let monitor_running = self.updates.borrow().running;
        if config.mode().game_owned() && (monitor_running || capture.testing_microphone()) {
            return Err(SpeechCaptureError::AlreadyRunning);
        }
        self.stop_watcher().await;
        *operation = None;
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
        let mut operation = self.operation.lock().await;
        let mut capture = self.capture.lock().await;
        if let Some(expected) = expected {
            capture.require_stamp(expected).await?;
            if capture.game_owned() {
                return Err(SpeechCaptureError::HoldConflict);
            }
        }
        self.stop_watcher().await;
        *operation = None;
        self.monitor.lock().await.stop().await;
        capture
            .finish_pause(CapturePause::MicrophoneTest, false)
            .await?;
        capture.stop().await;
        Ok(())
    }

    pub async fn stop_test(&self, resume: bool) -> Result<(), DeviceError> {
        let mut operation = self.operation.lock().await;
        self.ensure_live()?;
        let Some(selection) = operation.take() else {
            return Ok(());
        };
        self.stop_watcher().await;
        self.monitor.lock().await.stop().await;
        self.finish_test(&selection, resume).await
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
    use crate::settings::{
        InterfaceSettings, Language, MemorySettingsRepository, SettingsConfig, SettingsLifecycle,
        SettingsSource, SpeechSettings,
    };

    async fn input_fixture(
        capture: Arc<Mutex<SpeechSessionController>>,
    ) -> (Arc<SettingsOwner>, AudioInputOwner) {
        let settings = SettingsLifecycle::prepare(SettingsConfig {
            source: SettingsSource::initial(fixture_settings().values.clone()),
            repository: Arc::new(MemorySettingsRepository::new()),
        })
        .await
        .unwrap()
        .owner();
        let owner = AudioInputOwner::new(capture, &settings, None, CancellationToken::new());
        (settings, owner)
    }

    #[tokio::test]
    async fn microphone_test_rejects_foreign_request_before_discovery() {
        let capture = Arc::new(Mutex::new(SpeechSessionController::default()));
        let (_settings, owner) = input_fixture(capture.clone()).await;
        let stamp = capture.lock().await.observation().stamp();
        for (backend, device) in [("pulse", "other"), ("alsa", "fixture")] {
            assert!(
                matches!(owner.start_test(backend, device).await, Err(DeviceError::Invalid(reason)) if reason == "microphone selection changed")
            );
            assert_eq!(capture.lock().await.observation().stamp(), stamp);
        }
    }

    #[tokio::test]
    async fn microphone_test_coalesced_device_round_trip_cancels_both_stop_paths() {
        for explicit in [false, true] {
            let capture = Arc::new(Mutex::new(SpeechSessionController::default()));
            let (settings, owner) = input_fixture(capture.clone()).await;
            let mut controller = capture.lock().await;
            let _send = start_fixture_with_config(
                &mut controller,
                None,
                fixture_config_with_mode("continuous"),
            )
            .await;
            controller.pause_capture(CapturePause::MicrophoneTest).await;
            drop(controller);
            owner.monitor.lock().await.start_fixture("fixture");
            *owner.operation.lock().await = Some(owner.device.borrow().clone());
            for id in ["other", "fixture"] {
                settings
                    .edit::<SpeechSettings>(|s| s.asr.device_id = id.into())
                    .unwrap();
            }
            if explicit {
                owner.stop_test(true).await.unwrap();
            } else {
                owner.watch_test().await;
                let task = owner.watcher.lock().await.take().unwrap();
                tokio::time::timeout(std::time::Duration::from_secs(2), task)
                    .await
                    .unwrap()
                    .unwrap();
            }
            assert!(!owner.observe().borrow().running);
            let controller = capture.lock().await;
            assert!(!controller.testing_microphone());
            assert!(!controller.has_pending_capture());
            assert_eq!(controller.snapshot().phase, SpeechSessionPhase::Stopped);
        }
    }

    #[tokio::test]
    async fn microphone_test_coalesced_unrelated_edits_preserve_resume_on_both_stop_paths() {
        for explicit in [false, true] {
            let capture = Arc::new(Mutex::new(SpeechSessionController::default()));
            let (settings, owner) = input_fixture(capture.clone()).await;
            let mut controller = capture.lock().await;
            let _send = start_fixture_with_config(
                &mut controller,
                None,
                fixture_config_with_mode("continuous"),
            )
            .await;
            controller.pause_capture(CapturePause::MicrophoneTest).await;
            drop(controller);
            owner.monitor.lock().await.start_fixture("fixture");
            *owner.operation.lock().await = Some(owner.device.borrow().clone());
            settings
                .edit::<InterfaceSettings>(|s| s.language = Language::English)
                .unwrap();
            settings
                .edit::<SpeechSettings>(|s| s.asr.instant_send = true)
                .unwrap();
            settings
                .edit::<InterfaceSettings>(|s| s.font_size += 1)
                .unwrap();
            assert!(!owner.device.has_changed().unwrap());
            if explicit {
                owner.stop_test(true).await.unwrap();
            } else {
                owner.watch_test().await;
                owner.monitor.lock().await.stop().await;
                let task = owner.watcher.lock().await.take().unwrap();
                tokio::time::timeout(std::time::Duration::from_secs(2), task)
                    .await
                    .unwrap()
                    .unwrap();
            }
            assert!(!owner.observe().borrow().running);
            let mut controller = capture.lock().await;
            assert!(!controller.testing_microphone());
            assert_eq!(controller.snapshot().phase, SpeechSessionPhase::Listening);
            controller.stop().await;
        }
    }

    #[tokio::test]
    async fn sandbox_stop_cannot_cancel_game_capture() {
        let capture = Arc::new(Mutex::new(SpeechSessionController::default()));
        let (_settings, owner) = input_fixture(capture.clone()).await;
        let mut controller = capture.lock().await;
        let _send = start_fixture_with_config(
            &mut controller,
            None,
            fixture_config_with_mode("continuous").with_game_voice_activity(),
        )
        .await;
        let stamp = controller.observation().stamp();
        drop(controller);
        assert!(matches!(
            owner.stop_capture_at(Some(stamp)).await,
            Err(SpeechCaptureError::HoldConflict)
        ));
        assert_eq!(capture.lock().await.observation().stamp(), stamp);
        owner.stop_capture().await;
    }

    #[tokio::test]
    async fn microphone_test_device_change_releases_monitor_without_resuming_old_input() {
        let capture = Arc::new(Mutex::new(SpeechSessionController::default()));
        let (settings, owner) = input_fixture(capture.clone()).await;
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
        *owner.operation.lock().await = Some(owner.device.borrow().clone());
        owner.watch_test().await;
        settings
            .edit::<SpeechSettings>(|s| s.asr.device_id = "other".into())
            .unwrap();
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
            let (settings, owner) = input_fixture(capture.clone()).await;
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

            *owner.operation.lock().await = Some(owner.device.borrow().clone());
            settings
                .edit::<SpeechSettings>(|s| s.asr.instant_send = true)
                .unwrap();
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
