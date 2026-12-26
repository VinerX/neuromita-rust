//! Reconcile persisted speech selection with the official native service owner.
//! The watcher never owns another process or substitutes a different revision.

use std::{sync::Arc, time::Duration};
use tokio::sync::{Mutex, mpsc, watch};
use tokio_util::sync::CancellationToken;

use super::{
    AiService,
    native_model::{NativeModelSnapshot, NativePhase},
    native_service::AiHubNativeService,
    native_speech::NativeSpeechKind,
    runtime_status::{RuntimePhase, RuntimeSnapshot, ServiceRuntimeStatus},
    service_workers::{ServiceModel, ServiceWorkerRegistry},
};
use crate::{
    audio::controller::{CapturePause, SpeechCaptureError, SpeechSessionController},
    settings::{
        SettingsOwner, SpeechModelReference, SpeechSettings, TtsBackend, WorkerImplementation,
    },
};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Selection {
    requested: bool,
    preload: bool,
    model: Option<SpeechModelReference>,
    content: Option<String>,
    execution: Option<crate::settings::WorkerExecutionPreference>,
}

struct ReconcileDependencies<'a> {
    owner: &'a SettingsOwner,
    capture: &'a Mutex<SpeechSessionController>,
    stop: &'a CancellationToken,
}

#[derive(Default)]
struct CaptureReconfiguration {
    previous: Option<crate::settings::AsrPreferences>,
}

impl CaptureReconfiguration {
    fn input_changed(&self, speech: &SpeechSettings) -> bool {
        self.previous
            .as_ref()
            .is_some_and(|previous| !previous.same_capture_input(speech))
    }

    async fn observe_input(
        &mut self,
        capture: &Mutex<SpeechSessionController>,
        speech: &SpeechSettings,
    ) {
        if self.input_changed(speech) {
            capture.lock().await.stop().await;
        }
        self.previous = Some(speech.asr.clone());
    }

    async fn suspend(&mut self, capture: &Mutex<SpeechSessionController>) {
        capture
            .lock()
            .await
            .pause_capture(CapturePause::Reconfiguration)
            .await;
    }

    async fn stop(&mut self, controller: &mut SpeechSessionController) {
        controller.stop_if_active().await;
        let _ = controller
            .finish_pause(CapturePause::Reconfiguration, false)
            .await;
    }

    async fn settle(&mut self, controller: &mut SpeechSessionController, phase: RuntimePhase) {
        match phase {
            RuntimePhase::Starting | RuntimePhase::WorkerRunning => {}
            RuntimePhase::ModelReady => {
                match controller
                    .finish_pause(CapturePause::Reconfiguration, true)
                    .await
                {
                    Ok(()) | Err(SpeechCaptureError::StaleSuspension) => {}
                    Err(error) => {
                        tracing::warn!(%error, "failed to restore speech capture after ASR reconfiguration");
                    }
                }
            }
            _ => self.stop(controller).await,
        }
    }
}

impl Selection {
    fn read(settings: &SpeechSettings, service: AiService) -> Self {
        let requested = match service {
            AiService::Tts => settings.tts.enabled && settings.tts.backend == TtsBackend::Local,
            AiService::Asr => settings.asr.enabled,
            _ => false,
        };
        Self {
            requested,
            preload: requested && (service != AiService::Tts || settings.tts.local_auto_load),
            model: requested.then(|| settings.model_for(service)).flatten(),
            content: None,
            execution: Default::default(),
        }
    }

    fn from_profile(settings: &crate::settings::AppSettings, service: AiService) -> Self {
        let mut selection = Self::read(&settings.speech, service);
        selection.execution = selection.model.as_ref().and_then(|model| {
            settings
                .native_workers
                .for_package(model.worker_id()?)?
                .get(&model.model_id)
                .copied()
        });
        selection
    }

    fn native_model(&self) -> Result<Option<&SpeechModelReference>, String> {
        if !self.requested {
            return Ok(None);
        }
        let model = self
            .model
            .as_ref()
            .ok_or("No exact native speech model selected")?;
        if model.implementation != WorkerImplementation::Rust {
            return Err(
                "Legacy speech models are no longer supported; select an official native model"
                    .into(),
            );
        }
        if model.source.is_none() {
            return Err("Native model revision missing".into());
        }
        Ok(Some(model))
    }
}

#[derive(Debug)]
enum SpeechCommand {
    StartTts(SpeechModelReference),
    LoadOnDemand(SpeechModelReference, tokio::sync::oneshot::Sender<()>),
    RestartAsr,
}

enum Activation<'a> {
    Observe,
    Explicit,
    OnDemand(&'a mut tokio::sync::oneshot::Sender<()>),
}

impl Activation<'_> {
    async fn cancelled(self) {
        match self {
            Self::OnDemand(done) => done.closed().await,
            Self::Observe | Self::Explicit => std::future::pending().await,
        }
    }
}

pub struct LiveSpeechRuntime {
    native: Arc<AiHubNativeService>,
    registry: Arc<ServiceWorkerRegistry>,
    tts: Mutex<Option<Selection>>,
    asr: Mutex<Option<Selection>>,
    status: watch::Sender<RuntimeSnapshot>,
    tts_commands: mpsc::Sender<SpeechCommand>,
    asr_commands: mpsc::Sender<SpeechCommand>,
    tts_incoming: Mutex<mpsc::Receiver<SpeechCommand>>,
    asr_incoming: Mutex<mpsc::Receiver<SpeechCommand>>,
}

impl LiveSpeechRuntime {
    pub(crate) fn new(
        native: Arc<AiHubNativeService>,
        registry: Arc<ServiceWorkerRegistry>,
    ) -> Self {
        let (tts_commands, tts_incoming) = mpsc::channel(16);
        let (asr_commands, asr_incoming) = mpsc::channel(16);
        Self {
            native,
            registry,
            tts: Mutex::new(None),
            asr: Mutex::new(None),
            status: watch::channel(RuntimeSnapshot::default()).0,
            tts_commands,
            asr_commands,
            tts_incoming: Mutex::new(tts_incoming),
            asr_incoming: Mutex::new(asr_incoming),
        }
    }

    pub fn observe(&self) -> watch::Receiver<RuntimeSnapshot> {
        self.status.subscribe()
    }
    pub fn snapshot(&self) -> RuntimeSnapshot {
        self.status.borrow().clone()
    }

    pub(crate) fn start_local_tts(&self, model: SpeechModelReference) -> Result<(), String> {
        self.tts_commands
            .try_send(SpeechCommand::StartTts(model))
            .map_err(|error| error.to_string())
    }

    pub(super) async fn load_on_demand(&self, model: SpeechModelReference) -> Result<(), ()> {
        let (done, ready) = tokio::sync::oneshot::channel();
        self.tts_commands
            .try_send(SpeechCommand::LoadOnDemand(model, done))
            .map_err(|_| ())?;
        tokio::select! {
            result = ready => result.map_err(|_| ()),
            _ = self.tts_commands.closed() => Err(()),
        }
    }

    pub(crate) fn restart_asr(&self) -> Result<(), String> {
        self.asr_commands
            .try_send(SpeechCommand::RestartAsr)
            .map_err(|error| error.to_string())
    }

    fn kind(service: AiService) -> NativeSpeechKind {
        match service {
            AiService::Tts => NativeSpeechKind::Tts,
            AiService::Asr => NativeSpeechKind::Asr,
            _ => unreachable!("not a speech service"),
        }
    }

    fn set_status(&self, service: AiService, value: ServiceRuntimeStatus) {
        self.status.send_if_modified(|state| {
            if state.service(service) == value {
                false
            } else {
                state.services.insert(service, value);
                true
            }
        });
    }

    async fn publish_worker(
        &self,
        service: AiService,
        worker: &NativeModelSnapshot,
        revision: String,
        recovery: Option<super::runtime_status::RecoveryAttempts>,
    ) {
        let mut status = ServiceRuntimeStatus::from_native(worker, Some(revision.clone()));
        status.recovery = recovery.filter(|count| Some(count.generation) == status.generation);
        if service == AiService::Asr && status.phase == RuntimePhase::ModelReady {
            let model = SpeechModelReference::rust(worker.model_id.clone(), revision);
            status.asr_capabilities = self.native.asr_capabilities(&model).await.ok();
        }
        self.set_status(service, status);
    }

    async fn retire(&self, service: AiService) -> Result<(), String> {
        if let Some(active) = self.registry.active(service).map_err(|e| e.to_string())? {
            let revision = active
                .model
                .source_key()
                .ok_or("Active model revision missing")?;
            self.native
                .deactivate_exact_for_service(Self::kind(service), &active.model.model_id, revision)
                .await?;
        }
        Ok(())
    }

    async fn ready_worker(
        &self,
        service: AiService,
        model: &SpeechModelReference,
    ) -> Result<Option<NativeModelSnapshot>, String> {
        let expected = ServiceModel {
            service,
            model: model.clone(),
        };
        if self
            .registry
            .active(service)
            .map_err(|e| e.to_string())?
            .as_ref()
            == Some(&expected)
        {
            let snapshot = self.native.snapshot().await?;
            if let Some(worker) = snapshot
                .service_workers
                .into_iter()
                .find(|session| session.service == Self::kind(service))
                .and_then(|session| session.worker)
                && worker.model_id == model.model_id
                && worker.phase == NativePhase::Ready
            {
                return Ok(Some(worker));
            }
        }
        Ok(None)
    }

    pub(super) async fn tts_ready(&self, settings: &crate::settings::AppSettings) -> bool {
        let selection = Selection::from_profile(settings, AiService::Tts);
        let Ok(Some(model)) = selection.native_model() else {
            return false;
        };
        let Ok(applied) = self.tts.try_lock() else {
            return false;
        };
        if applied.as_ref().is_some_and(|previous| {
            previous.model == selection.model && previous.execution != selection.execution
        }) {
            return false;
        }
        matches!(self.ready_worker(AiService::Tts, model).await, Ok(Some(_)))
    }

    async fn activate(
        &self,
        service: AiService,
        model: &SpeechModelReference,
        desired: &Selection,
        dependencies: &ReconcileDependencies<'_>,
        activation: Activation<'_>,
    ) -> Result<Option<NativeModelSnapshot>, String> {
        if model.worker_id().is_none() {
            self.native.refresh().await?;
        }
        let revision = model.source_key().ok_or("Native model revision missing")?;
        if let Some(worker) = self.ready_worker(service, model).await? {
            return Ok(Some(worker));
        }
        self.retire(service).await?;
        let launch =
            self.native
                .activate_exact_for_service(Self::kind(service), &model.model_id, revision);
        let on_demand = matches!(activation, Activation::OnDemand(_));
        let selection_changed = async {
            let mut updates = dependencies.owner.subscribe();
            let mut expected = desired.clone();
            expected.content = None;
            loop {
                let snapshot = updates.borrow_and_update().clone();
                if snapshot.closed
                    || (on_demand && !snapshot.values.speech.tts.local_lazy_init)
                    || Selection::from_profile(&snapshot.values, service) != expected
                {
                    return;
                }
                if updates.changed().await.is_err() {
                    return;
                }
            }
        };
        tokio::select! {
            biased;
            _ = dependencies.stop.cancelled() => Ok(None),
            _ = selection_changed => Ok(None),
            _ = activation.cancelled() => Ok(None),
            result = launch => result.map(Some),
        }
    }

    fn selection(&self, settings: &crate::settings::AppSettings, service: AiService) -> Selection {
        let mut selection = Selection::from_profile(settings, service);
        selection.content = selection
            .model
            .as_ref()
            .and_then(|model| self.native.selected_worker_content(model));
        selection
    }

    async fn settle_asr(
        &self,
        desired: &Selection,
        owner: &SettingsOwner,
        capture: &Mutex<SpeechSessionController>,
        reconfiguration: &mut CaptureReconfiguration,
        stop: &CancellationToken,
    ) {
        // Input can change while the worker starts or while we wait for the microphone.
        let mut controller = capture.lock().await;
        let Ok(current) = owner.snapshot_all() else {
            reconfiguration.stop(&mut controller).await;
            return;
        };
        let speech = &current.values.speech;
        if stop.is_cancelled()
            || current.closed
            || !speech.asr.enabled
            || reconfiguration.input_changed(speech)
        {
            reconfiguration.stop(&mut controller).await;
            return;
        }
        if &self.selection(&current.values, AiService::Asr) != desired {
            return;
        }
        let phase = self.snapshot().service(AiService::Asr).phase;
        if phase == RuntimePhase::ModelReady {
            controller.reconciled_input(speech);
        }
        reconfiguration.settle(&mut controller, phase).await;
    }

    async fn reconcile_service(
        &self,
        service: AiService,
        settings: &crate::settings::AppSettings,
        dependencies: &ReconcileDependencies<'_>,
        reconfiguration: &mut CaptureReconfiguration,
        activation: Activation<'_>,
    ) {
        let explicit = !matches!(activation, Activation::Observe);
        let ReconcileDependencies {
            owner,
            capture,
            stop,
        } = *dependencies;
        let slot = match service {
            AiService::Tts => &self.tts,
            AiService::Asr => &self.asr,
            _ => unreachable!(),
        };
        let mut applied = slot.lock().await;
        if stop.is_cancelled() {
            return;
        }
        if service == AiService::Asr {
            reconfiguration
                .observe_input(capture, &settings.speech)
                .await;
        }
        let desired = self.selection(settings, service);
        let active = self.registry.active(service);
        let disabled_worker =
            !desired.requested && active.as_ref().is_ok_and(|active| active.is_some());
        if applied.as_ref() == Some(&desired) && !disabled_worker && !explicit {
            drop(applied);
            if service == AiService::Asr {
                self.settle_asr(&desired, owner, capture, reconfiguration, stop)
                    .await;
            }
            return;
        }
        if service == AiService::Asr {
            reconfiguration.suspend(capture).await;
        }
        let result = match desired.native_model() {
            Ok(Some(model)) if !desired.preload && !explicit => {
                let expected = ServiceModel {
                    service,
                    model: model.clone(),
                };
                let execution_changed = applied.as_ref().is_some_and(|current| {
                    current.model == desired.model && current.execution != desired.execution
                });
                match active {
                    Ok(Some(active)) if active == expected && !execution_changed => {
                        self.native.snapshot().await.map(|snapshot| {
                            snapshot
                                .service_workers
                                .into_iter()
                                .find(|session| session.service == Self::kind(service))
                                .and_then(|session| session.worker)
                        })
                    }
                    Ok(Some(active)) if active == expected => match self.retire(service).await {
                        Ok(()) => {
                            self.activate(service, model, &desired, dependencies, activation)
                                .await
                        }
                        Err(error) => Err(error),
                    },
                    Ok(Some(_)) => self.retire(service).await.map(|_| None),
                    Ok(None) => Ok(None),
                    Err(error) => Err(error.to_string()),
                }
            }
            Ok(Some(model)) => {
                self.set_status(
                    service,
                    ServiceRuntimeStatus {
                        phase: RuntimePhase::Starting,
                        pending_model: Some(model.model_id.clone()),
                        ..Default::default()
                    },
                );
                let execution_changed = applied.as_ref().is_some_and(|current| {
                    current.model == desired.model && current.execution != desired.execution
                });
                if execution_changed || (explicit && service == AiService::Asr) {
                    match self.retire(service).await {
                        Ok(()) => {
                            self.activate(service, model, &desired, dependencies, activation)
                                .await
                        }
                        Err(error) => Err(error),
                    }
                } else {
                    self.activate(service, model, &desired, dependencies, activation)
                        .await
                }
            }
            Ok(None) => self.retire(service).await.map(|_| None),
            Err(_) if !desired.preload && desired.model.is_none() => {
                self.retire(service).await.map(|_| None)
            }
            Err(error) => {
                let _ = self.retire(service).await;
                Err(error)
            }
        };
        let current = owner
            .snapshot_all()
            .ok()
            .filter(|snapshot| !snapshot.closed)
            .map(|snapshot| self.selection(&snapshot.values, service));
        if stop.is_cancelled() || current.as_ref() != Some(&desired) {
            // A package cutover owns process replacement. A watcher that read
            // the old content pin must not retire the newly published process.
            let disabled = current.as_ref().is_none_or(|current| !current.requested);
            let only_content_changed = current.is_some_and(|mut current| {
                current.content.clone_from(&desired.content);
                current == desired
            });
            if stop.is_cancelled() || !only_content_changed {
                if let Err(error) = self.retire(service).await {
                    tracing::warn!(?service, %error, "stale speech worker shutdown failed");
                }
                self.set_status(service, ServiceRuntimeStatus::default());
            }
            *applied = None;
            if service == AiService::Asr && (stop.is_cancelled() || disabled) {
                let mut controller = capture.lock().await;
                reconfiguration.stop(&mut controller).await;
            }
            return;
        }
        match result {
            Ok(Some(worker)) => {
                self.publish_worker(
                    service,
                    &worker,
                    desired
                        .model
                        .as_ref()
                        .and_then(|model| model.source_key().map(str::to_owned))
                        .expect("validated revision"),
                    None,
                )
                .await
            }
            Ok(None) => self.set_status(service, ServiceRuntimeStatus::default()),
            Err(error) => {
                // Failed desired selection cannot leave a different generation available to inference.
                if let Err(cleanup) = self.retire(service).await {
                    tracing::warn!(?service, %cleanup, "speech worker shutdown failed");
                }
                self.set_status(
                    service,
                    ServiceRuntimeStatus {
                        phase: RuntimePhase::Failed,
                        last_error: Some(error),
                        ..Default::default()
                    },
                );
            }
        }
        *applied = Some(desired.clone());
        drop(applied);
        if service == AiService::Asr {
            self.settle_asr(&desired, owner, capture, reconfiguration, stop)
                .await;
        }
    }

    pub async fn refresh(&self) -> RuntimeSnapshot {
        for (service, slot) in [(AiService::Tts, &self.tts), (AiService::Asr, &self.asr)] {
            let Ok(applied) = slot.try_lock() else {
                continue;
            };
            let Some(model) = applied
                .as_ref()
                .and_then(|selection| selection.native_model().ok().flatten())
            else {
                continue;
            };
            let snapshot = match self.native.snapshot().await {
                Ok(snapshot) => snapshot,
                Err(error) => {
                    if service == AiService::Asr {
                        self.set_status(
                            service,
                            ServiceRuntimeStatus {
                                phase: RuntimePhase::Failed,
                                last_error: Some(error.to_string()),
                                ..Default::default()
                            },
                        );
                    }
                    continue;
                }
            };
            if let Some(session) = snapshot.service_workers.into_iter().find(|session| {
                session.service == Self::kind(service)
                    && session.choice.model_id == model.model_id
                    && self
                        .registry
                        .active(service)
                        .is_ok_and(|active| active.is_some_and(|active| active.model == *model))
            }) && let Some(worker) = session.worker
            {
                self.publish_worker(
                    service,
                    &worker,
                    model
                        .source_key()
                        .map(str::to_owned)
                        .expect("validated revision"),
                    session.recovery,
                )
                .await;
            } else if self.snapshot().service(service).phase == RuntimePhase::ModelReady
                || (service == AiService::Asr
                    && matches!(
                        self.snapshot().service(service).phase,
                        RuntimePhase::Starting | RuntimePhase::WorkerRunning
                    ))
            {
                self.set_status(
                    service,
                    if applied.as_ref().is_some_and(|selection| selection.preload) {
                        ServiceRuntimeStatus {
                            phase: RuntimePhase::Failed,
                            last_error: Some("Selected native speech session is missing".into()),
                            ..Default::default()
                        }
                    } else {
                        ServiceRuntimeStatus::default()
                    },
                );
            }
        }
        self.snapshot()
    }
}

pub(crate) async fn watch_speech_settings(
    runtime: Arc<LiveSpeechRuntime>,
    owner: Arc<SettingsOwner>,
    capture: Arc<Mutex<SpeechSessionController>>,
    updates: watch::Receiver<Arc<crate::settings::SettingsSnapshot>>,
    stop: CancellationToken,
) {
    tokio::join!(
        watch_service(
            &runtime,
            AiService::Tts,
            &owner,
            &capture,
            updates.clone(),
            &stop
        ),
        watch_service(
            &runtime,
            AiService::Asr,
            &owner,
            &capture,
            updates.clone(),
            &stop
        ),
        async {
            let mut rvc_updates = updates;
            let mut poll = tokio::time::interval(Duration::from_secs(3));
            poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                if stop.is_cancelled() || rvc_updates.borrow_and_update().closed {
                    break;
                }
                runtime.native.reconcile_rvc().await;
                tokio::select! {
                    _ = stop.cancelled() => break,
                    result = rvc_updates.changed() => if result.is_err() { break; },
                    _ = poll.tick() => { runtime.refresh().await; }
                }
            }
        },
    );
}

async fn watch_service(
    runtime: &LiveSpeechRuntime,
    service: AiService,
    owner: &SettingsOwner,
    capture: &Mutex<SpeechSessionController>,
    mut updates: watch::Receiver<Arc<crate::settings::SettingsSnapshot>>,
    stop: &CancellationToken,
) {
    let mut incoming = match service {
        AiService::Tts => runtime.tts_incoming.lock().await,
        AiService::Asr => runtime.asr_incoming.lock().await,
        _ => unreachable!("not a speech service"),
    };
    let mut poll = tokio::time::interval(Duration::from_secs(3));
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut status = runtime.observe();
    let mut reconfiguration = CaptureReconfiguration::default();
    let dependencies = ReconcileDependencies {
        owner,
        capture,
        stop,
    };
    loop {
        let settings = updates.borrow_and_update().clone();
        if stop.is_cancelled() || settings.closed {
            break;
        }
        runtime
            .reconcile_service(
                service,
                &settings.values,
                &dependencies,
                &mut reconfiguration,
                Activation::Observe,
            )
            .await;
        tokio::select! {
            biased;
            _ = stop.cancelled() => break,
            result = updates.changed() => if result.is_err() { break; },
            command = incoming.recv() => {
                let Some(command) = command else { break; };
                let Ok(snapshot) = owner.snapshot_all() else { continue; };
                if snapshot.closed { break; }
                let (expected, mut completion) = match command {
                    SpeechCommand::StartTts(model) => (Some(model), None),
                    SpeechCommand::RestartAsr => (None, None),
                    SpeechCommand::LoadOnDemand(model, done) => {
                        if done.is_closed() || !snapshot.values.speech.tts.local_lazy_init {
                            continue;
                        }
                        (Some(model), Some(done))
                    }
                };
                let desired = Selection::from_profile(&snapshot.values, service);
                if desired.requested && expected.as_ref().is_none_or(|model| desired.model.as_ref() == Some(model)) {
                    runtime
                        .reconcile_service(
                            service,
                            &snapshot.values,
                            &dependencies,
                            &mut reconfiguration,
                            completion.as_mut().map_or(Activation::Explicit, Activation::OnDemand),
                        )
                        .await;
                    if let Some(done) = completion
                        && runtime.snapshot().service(service).phase == RuntimePhase::ModelReady {
                        let _ = done.send(());
                    }
                }
            },
            result = status.changed(), if service == AiService::Asr => {
                if result.is_err() { break; }
            }
            _ = poll.tick() => {}
        }
    }
    if service == AiService::Asr {
        capture.lock().await.stop().await;
    }
    incoming.close();
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::audio::controller::{
        SpeechSessionPhase, fixture_config_with_mode, start_fixture_with_config,
    };

    async fn start_reconfigurable_capture(
        capture: &Mutex<SpeechSessionController>,
        mode: &str,
    ) -> mpsc::Sender<crate::audio::device::DeviceError> {
        start_fixture_with_config(
            &mut *capture.lock().await,
            None,
            fixture_config_with_mode(mode),
        )
        .await
    }

    #[tokio::test]
    async fn capture_reconfiguration_delivery_policy_preserves_game_hold() {
        let capture = Mutex::new(SpeechSessionController::default());
        let mut change = CaptureReconfiguration::default();
        let mut speech = SpeechSettings::default();
        speech.asr.enabled = true;
        speech.asr.input_mode = "push_to_talk".into();
        speech.asr.instant_send = true;
        change.observe_input(&capture, &speech).await;
        let _send = start_fixture_with_config(
            &mut *capture.lock().await,
            Some(uuid::Uuid::new_v4()),
            fixture_config_with_mode("push_to_talk").with_one_shot_hold(),
        )
        .await;
        let listening = capture.lock().await.observation();
        speech.asr.instant_send = false;
        change.observe_input(&capture, &speech).await;
        let mut controller = capture.lock().await;
        assert_eq!(controller.observation(), listening);
        controller.stop().await;
    }

    #[tokio::test]
    async fn capture_reconfiguration_waits_for_both_microphone_owners() {
        for test_first in [true, false] {
            for ready_first in [true, false] {
                let capture = Mutex::new(SpeechSessionController::default());
                let _send = start_reconfigurable_capture(&capture, "continuous").await;
                let mut change = CaptureReconfiguration::default();
                if test_first {
                    capture
                        .lock()
                        .await
                        .pause_capture(CapturePause::MicrophoneTest)
                        .await;
                }
                change.suspend(&capture).await;
                if !test_first {
                    capture
                        .lock()
                        .await
                        .pause_capture(CapturePause::MicrophoneTest)
                        .await;
                }
                let mut controller = capture.lock().await;
                let paused = controller.observation();
                assert_eq!(paused.snapshot.phase, SpeechSessionPhase::Stopped);
                for first in [true, false] {
                    if first == ready_first {
                        change
                            .settle(&mut controller, RuntimePhase::ModelReady)
                            .await;
                    } else {
                        controller
                            .finish_pause(CapturePause::MicrophoneTest, true)
                            .await
                            .unwrap();
                    }
                    if first {
                        assert_eq!(controller.observation(), paused);
                        assert!(controller.has_pending_capture());
                    }
                }
                assert_eq!(controller.snapshot().phase, SpeechSessionPhase::Listening);
                assert!(!controller.has_pending_capture());
                controller.stop().await;
            }
        }
    }

    #[tokio::test]
    async fn capture_reconfiguration_monitor_release_revokes_hold() {
        let capture = Mutex::new(SpeechSessionController::default());
        let _send = start_reconfigurable_capture(&capture, "radio").await;
        let mut change = CaptureReconfiguration::default();
        change.suspend(&capture).await;
        let mut controller = capture.lock().await;
        controller.pause_capture(CapturePause::MicrophoneTest).await;
        change
            .settle(&mut controller, RuntimePhase::ModelReady)
            .await;
        controller.press(false).await.unwrap();
        controller
            .finish_pause(CapturePause::MicrophoneTest, true)
            .await
            .unwrap();
        assert_eq!(controller.snapshot().phase, SpeechSessionPhase::Stopped);
        assert!(!controller.has_pending_capture());
    }

    #[tokio::test]
    async fn capture_reconfiguration_restores_continuous_and_manual_modes() {
        for mode in ["continuous", "radio", "push_to_talk"] {
            let capture = Mutex::new(SpeechSessionController::default());
            let _send = start_reconfigurable_capture(&capture, mode).await;
            let mut change = CaptureReconfiguration::default();
            change.suspend(&capture).await;
            change.suspend(&capture).await;
            let mut controller = capture.lock().await;
            for phase in [RuntimePhase::Starting, RuntimePhase::WorkerRunning] {
                change.settle(&mut controller, phase).await;
                assert_eq!(controller.snapshot().phase, SpeechSessionPhase::Stopped);
                assert!(controller.has_pending_capture());
            }
            change
                .settle(&mut controller, RuntimePhase::ModelReady)
                .await;
            let observation = controller.observation();
            assert_eq!(observation.snapshot.phase, SpeechSessionPhase::Listening);
            assert_eq!(observation.manual_hold, mode == "push_to_talk");
            assert!(!controller.has_pending_capture());
            controller.stop().await;
        }
    }

    #[tokio::test]
    async fn capture_reconfiguration_drops_failed_or_superseded_sessions() {
        let capture = Mutex::new(SpeechSessionController::default());
        let mut change = CaptureReconfiguration::default();
        for suspended in [false, true] {
            for phase in [RuntimePhase::Failed, ServiceRuntimeStatus::default().phase] {
                let _send = start_reconfigurable_capture(&capture, "continuous").await;
                if suspended {
                    change.suspend(&capture).await;
                }
                let mut controller = capture.lock().await;
                change.settle(&mut controller, phase).await;
                change
                    .settle(&mut controller, RuntimePhase::ModelReady)
                    .await;
                assert!(!controller.has_pending_capture());
                assert_eq!(controller.snapshot().phase, SpeechSessionPhase::Stopped);
            }
        }
        let _send = start_reconfigurable_capture(&capture, "continuous").await;
        change.suspend(&capture).await;
        {
            let mut controller = capture.lock().await;
            assert!(matches!(
                controller.validate_request(&fixture_config_with_mode("push_to_talk")),
                Err(SpeechCaptureError::AlreadyRunning)
            ));
            assert!(controller.has_pending_capture());
            change.stop(&mut controller).await;
        }
        let _replacement = start_reconfigurable_capture(&capture, "push_to_talk").await;
        let mut controller = capture.lock().await;
        let replacement = controller.observation();
        change
            .settle(&mut controller, RuntimePhase::ModelReady)
            .await;
        assert_eq!(controller.observation(), replacement);
        controller.stop().await;
    }

    #[tokio::test]
    async fn capture_reconfiguration_release_during_model_change_stays_stopped() {
        for scoped in [false, true] {
            let capture = Mutex::new(SpeechSessionController::default());
            let id = uuid::Uuid::new_v4();
            let _send = start_fixture_with_config(
                &mut *capture.lock().await,
                scoped.then_some(id),
                fixture_config_with_mode("push_to_talk"),
            )
            .await;
            if !scoped {
                capture.lock().await.press(true).await.unwrap();
            }
            let mut change = CaptureReconfiguration::default();
            change.suspend(&capture).await;
            let mut controller = capture.lock().await;
            change
                .settle(&mut controller, RuntimePhase::WorkerRunning)
                .await;
            if scoped {
                controller.end_hold(id).await;
            } else {
                controller.press(false).await.unwrap();
            }
            change
                .settle(&mut controller, RuntimePhase::ModelReady)
                .await;
            assert_eq!(controller.snapshot().phase, SpeechSessionPhase::Stopped);
            assert!(!controller.has_pending_capture());
        }
    }

    #[tokio::test]
    async fn capture_reconfiguration_game_modes_require_a_new_game_request() {
        for held in [false, true] {
            let capture = Mutex::new(SpeechSessionController::default());
            let config = fixture_config_with_mode("push_to_talk");
            let config = if held {
                config.with_one_shot_hold()
            } else {
                config.with_game_voice_activity()
            };
            let _send = start_fixture_with_config(
                &mut *capture.lock().await,
                held.then(uuid::Uuid::new_v4),
                config,
            )
            .await;
            let mut change = CaptureReconfiguration::default();
            change.suspend(&capture).await;
            assert!(!capture.lock().await.has_pending_capture());
            let mut controller = capture.lock().await;
            change
                .settle(&mut controller, RuntimePhase::ModelReady)
                .await;
            assert_eq!(controller.snapshot().phase, SpeechSessionPhase::Stopped);
        }
    }

    #[tokio::test]
    async fn capture_reconfiguration_distinguishes_model_switch_from_disable_and_input_change() {
        for disable in [false, true] {
            let capture = Mutex::new(SpeechSessionController::default());
            let mut change = CaptureReconfiguration::default();
            let mut speech = SpeechSettings::default();
            speech.asr.enabled = true;
            speech.asr.input_mode = "continuous".into();
            speech
                .select_model(
                    AiService::Asr,
                    Some(SpeechModelReference::rust("first", "a".repeat(64))),
                )
                .unwrap();
            change.observe_input(&capture, &speech).await;
            let _send = start_reconfigurable_capture(&capture, "continuous").await;
            let old = Selection::read(&speech, AiService::Asr);
            speech
                .select_model(
                    AiService::Asr,
                    Some(SpeechModelReference::rust("second", "b".repeat(64))),
                )
                .unwrap();
            assert_ne!(old, Selection::read(&speech, AiService::Asr));
            change.observe_input(&capture, &speech).await;
            change.suspend(&capture).await;
            assert!(capture.lock().await.has_pending_capture());
            if disable {
                speech.asr.enabled = false;
            } else {
                speech.asr.input_mode = "radio".into();
            }
            assert!(change.input_changed(&speech));
            change.observe_input(&capture, &speech).await;
            let mut controller = capture.lock().await;
            change
                .settle(&mut controller, RuntimePhase::ModelReady)
                .await;
            assert_eq!(controller.snapshot().phase, SpeechSessionPhase::Stopped);
            assert!(!controller.has_pending_capture());
        }
    }

    #[tokio::test]
    async fn capture_reconfiguration_late_ready_rechecks_input_and_shutdown() {
        use crate::settings::{
            AppSettings, MemorySettingsRepository, SettingsConfig, SettingsLifecycle,
            SettingsSource,
        };
        let mut profile = AppSettings::initial_profile();
        profile.speech.asr.enabled = true;
        profile.speech.asr.input_mode = "continuous".into();
        profile
            .speech
            .select_model(
                AiService::Asr,
                Some(SpeechModelReference::rust("fixture", "gigaam-v3")),
            )
            .unwrap();
        let lifecycle = SettingsLifecycle::prepare(SettingsConfig {
            source: SettingsSource::initial(profile),
            repository: Arc::new(MemorySettingsRepository::new()),
        })
        .await
        .unwrap();
        let owner = lifecycle.owner();
        let root = std::env::temp_dir().join(format!("asr-settle-{}", uuid::Uuid::new_v4()));
        let native = AiHubNativeService::new(root);
        let live = LiveSpeechRuntime::new(native.clone(), ServiceWorkerRegistry::new());
        let current = owner.snapshot_all().unwrap();
        let desired = live.selection(&current.values, AiService::Asr);
        assert!(desired.requested);
        live.set_status(
            AiService::Asr,
            ServiceRuntimeStatus {
                phase: RuntimePhase::ModelReady,
                ..Default::default()
            },
        );

        for (mode, cancel, expected) in [
            ("continuous", false, SpeechSessionPhase::Listening),
            ("radio", false, SpeechSessionPhase::Stopped),
            ("continuous", true, SpeechSessionPhase::Stopped),
        ] {
            let capture = Mutex::new(SpeechSessionController::default());
            let mut change = CaptureReconfiguration::default();
            let mut before = current.values.speech.clone();
            before.asr.input_mode = mode.into();
            change.observe_input(&capture, &before).await;
            let _send = start_reconfigurable_capture(&capture, mode).await;
            change.suspend(&capture).await;
            assert!(capture.lock().await.has_pending_capture());
            let stop = CancellationToken::new();
            if cancel {
                stop.cancel();
            }
            live.settle_asr(&desired, &owner, &capture, &mut change, &stop)
                .await;
            assert_eq!(capture.lock().await.snapshot().phase, expected);
            assert!(!capture.lock().await.has_pending_capture());
            capture.lock().await.stop().await;
        }
        native.shutdown().await;
    }

    #[tokio::test]
    async fn abandoned_cold_start_releases_owner_and_failed_selection_can_retry() {
        use crate::settings::{
            AppSettings, MemorySettingsRepository, SettingsConfig, SettingsLifecycle,
            SettingsSource,
        };
        let model = SpeechModelReference::rust("v5_ru", "silero-tts");
        let mut settings = AppSettings::initial_profile();
        settings.speech.tts.enabled = true;
        settings.speech.tts.backend = TtsBackend::Local;
        settings.speech.tts.local_auto_load = false;
        settings.speech.tts.local_lazy_init = true;
        settings
            .speech
            .select_model(AiService::Tts, Some(model.clone()))
            .unwrap();
        let lifecycle = SettingsLifecycle::prepare(SettingsConfig {
            source: SettingsSource::initial(settings),
            repository: Arc::new(MemorySettingsRepository::new()),
        })
        .await
        .unwrap();
        let owner = lifecycle.owner();
        let registry = ServiceWorkerRegistry::new();
        let root = std::env::temp_dir().join(format!("tts-retry-{}", uuid::Uuid::new_v4()));
        let native = AiHubNativeService::with_registry(root, registry.clone());
        let live = LiveSpeechRuntime::new(native.clone(), registry.clone());
        let claim = registry
            .claim(ServiceModel {
                service: AiService::Tts,
                model: model.clone(),
            })
            .unwrap();
        let saved = owner.snapshot_all().unwrap();
        assert!(!live.tts_ready(&saved.values).await);
        drop(claim);

        let capture = Mutex::new(SpeechSessionController::default());
        let stop = CancellationToken::new();
        let deps = ReconcileDependencies {
            owner: &owner,
            capture: &capture,
            stop: &stop,
        };
        let mut reconfiguration = CaptureReconfiguration::default();
        for expected in [
            RuntimePhase::Stopped,
            RuntimePhase::Failed,
            RuntimePhase::Stopped,
        ] {
            let gate = registry.transition_gate(AiService::Tts).await;
            let (mut done, waiting) = tokio::sync::oneshot::channel();
            let mut start = Box::pin(live.reconcile_service(
                AiService::Tts,
                &saved.values,
                &deps,
                &mut reconfiguration,
                Activation::OnDemand(&mut done),
            ));
            let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
            assert!(start.as_mut().poll(&mut cx).is_pending());
            assert_eq!(
                live.snapshot().service(AiService::Tts).phase,
                RuntimePhase::Starting
            );
            if expected == RuntimePhase::Stopped {
                drop(waiting);
            } else {
                drop(gate);
            }
            tokio::time::timeout(Duration::from_secs(2), start)
                .await
                .unwrap();
            assert_eq!(live.snapshot().service(AiService::Tts).phase, expected);
            assert!(registry.active(AiService::Tts).unwrap().is_none());
        }
        native.shutdown().await;
    }

    #[tokio::test]
    async fn on_demand_waits_for_owner_and_observes_cancellation_and_shutdown() {
        let root = std::env::temp_dir().join(format!("tts-on-demand-{}", uuid::Uuid::new_v4()));
        let native = AiHubNativeService::new(root);
        let live = LiveSpeechRuntime::new(native.clone(), ServiceWorkerRegistry::new());
        let model = SpeechModelReference::rust("shared", "a".repeat(64));
        let mut incoming = live.tts_incoming.lock().await;
        fn assert_pending(future: &mut std::pin::Pin<Box<impl std::future::Future>>) {
            let mut context = std::task::Context::from_waker(std::task::Waker::noop());
            assert!(future.as_mut().poll(&mut context).is_pending());
        }
        let mut first = Box::pin(live.load_on_demand(model.clone()));
        assert_pending(&mut first);
        let SpeechCommand::LoadOnDemand(expected, done) = incoming.try_recv().unwrap() else {
            panic!("expected an on-demand request");
        };
        assert_eq!(expected, model);
        assert_pending(&mut first);
        done.send(()).unwrap();
        first.await.unwrap();

        let mut abandoned = Box::pin(live.load_on_demand(model.clone()));
        assert_pending(&mut abandoned);
        drop(abandoned);
        let SpeechCommand::LoadOnDemand(_, done) = incoming.try_recv().unwrap() else {
            panic!("expected a cancelled request");
        };
        assert!(done.is_closed());

        let mut waiting = Box::pin(live.load_on_demand(model));
        assert_pending(&mut waiting);
        incoming.close();
        assert!(waiting.await.is_err());
        native.shutdown().await;
    }

    #[tokio::test]
    async fn presenter_observation_follows_owner_and_clears_on_drop() {
        let root = std::env::temp_dir().join(format!("runtime-observer-{}", uuid::Uuid::new_v4()));
        let native = AiHubNativeService::new(root);
        let live = Arc::new(LiveSpeechRuntime::new(
            native.clone(),
            ServiceWorkerRegistry::new(),
        ));
        let presenter = crate::presentation::RuntimeStatePresenter::new(Arc::downgrade(&live));
        let mut observed = presenter.observe();
        assert_eq!(observed.sample(), Some(RuntimeSnapshot::default()));
        let status = ServiceRuntimeStatus {
            phase: RuntimePhase::Starting,
            pending_model: Some("fixture".into()),
            ..Default::default()
        };
        live.set_status(AiService::Asr, status.clone());
        assert_eq!(observed.changed().await.service(AiService::Asr), status);
        assert_eq!(observed.sample(), None);
        live.set_status(
            AiService::Asr,
            ServiceRuntimeStatus {
                phase: RuntimePhase::Failed,
                last_error: Some("fixture".into()),
                ..Default::default()
            },
        );
        assert!(observed.sample().is_some());
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), observed.changed())
                .await
                .is_err()
        );
        drop(live);
        assert_eq!(observed.changed().await, RuntimeSnapshot::default());
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), observed.changed())
                .await
                .is_err()
        );
        native.shutdown().await;
    }

    #[tokio::test]
    async fn presenter_receives_only_current_worker_recovery_receipts() {
        use crate::ai_runtime::{
            native_model::{NativeBackend, NativeFailure, NativePhase},
            runtime_status::RecoveryAttempts,
        };
        let root = std::env::temp_dir().join(format!("runtime-recovery-{}", uuid::Uuid::new_v4()));
        let native = AiHubNativeService::new(root);
        let live = Arc::new(LiveSpeechRuntime::new(
            native.clone(),
            ServiceWorkerRegistry::new(),
        ));
        let presenter = crate::presentation::RuntimeStatePresenter::new(Arc::downgrade(&live));
        let mut observed = presenter.observe();
        assert_eq!(observed.sample(), Some(RuntimeSnapshot::default()));
        let failed_id = uuid::Uuid::new_v4();
        let replacement_id = uuid::Uuid::new_v4();
        let mut worker = NativeModelSnapshot {
            model_id: "fixture".into(),
            backend: NativeBackend::Cpu,
            session_id: failed_id,
            phase: NativePhase::Failed,
            last_failure: Some(NativeFailure::Timeout),
        };
        let count = RecoveryAttempts {
            generation: failed_id,
            attempted: 1,
            maximum: 1,
            exhausted: true,
        };
        live.publish_worker(
            AiService::Asr,
            &worker,
            "fixture".into(),
            Some(count.clone()),
        )
        .await;
        let observed_failed = observed.changed().await.service(AiService::Asr);
        assert_eq!(observed_failed.generation, Some(failed_id));
        assert_eq!(observed_failed.recovery, Some(count.clone()));
        worker.session_id = replacement_id;
        worker.phase = NativePhase::Ready;
        worker.last_failure = None;
        live.publish_worker(AiService::Asr, &worker, "fixture".into(), Some(count))
            .await;
        let observed_new = observed.changed().await.service(AiService::Asr);
        assert_eq!(observed_new.generation, Some(replacement_id));
        assert_eq!(observed_new.recovery, None);
        let healthy = RecoveryAttempts {
            generation: replacement_id,
            attempted: 1,
            maximum: 1,
            exhausted: false,
        };
        live.publish_worker(
            AiService::Asr,
            &worker,
            "fixture".into(),
            Some(healthy.clone()),
        )
        .await;
        assert_eq!(
            observed.changed().await.service(AiService::Asr).recovery,
            Some(healthy)
        );
        native.shutdown().await;
    }

    #[tokio::test]
    async fn stale_model_selection_cannot_restore_an_old_worker() {
        use crate::settings::{
            AppSettings, MemorySettingsRepository, SettingsConfig, SettingsLifecycle,
            SettingsSource,
        };

        let lifecycle = SettingsLifecycle::prepare(SettingsConfig {
            source: SettingsSource::initial(AppSettings::initial_profile()),
            repository: Arc::new(MemorySettingsRepository::new()),
        })
        .await
        .unwrap();
        let owner = lifecycle.owner();
        let old_tts = SpeechModelReference::rust("old", "f5-tts");
        let new_tts = SpeechModelReference::rust("new", "silero-tts");
        let asr = SpeechModelReference::rust("fixture", "gigaam-v3");

        owner
            .commit_speech_selection(AiService::Tts, None, Some(old_tts.clone()), None)
            .unwrap();
        owner
            .commit_speech_selection(
                AiService::Tts,
                Some(old_tts.clone()),
                Some(new_tts.clone()),
                None,
            )
            .unwrap();
        owner
            .commit_speech_selection(AiService::Asr, None, Some(asr.clone()), None)
            .unwrap();
        assert!(
            owner
                .commit_speech_selection(AiService::Tts, None, Some(old_tts), None)
                .is_err()
        );

        let snapshot = owner.snapshot_all().unwrap();
        assert_eq!(
            snapshot.values.speech.model_for(AiService::Tts),
            Some(new_tts)
        );
        assert_eq!(snapshot.values.speech.model_for(AiService::Asr), Some(asr));
    }

    #[test]
    fn manual_tts_is_distinct_from_disabled_tts() {
        let mut speech = SpeechSettings::default();
        speech.tts.backend = TtsBackend::Local;
        speech.tts.enabled = true;
        speech.tts.local_auto_load = false;
        let model = SpeechModelReference::rust("native", "a".repeat(64));
        speech
            .select_model(AiService::Tts, Some(model.clone()))
            .unwrap();
        let manual = Selection::read(&speech, AiService::Tts);
        assert!(manual.requested);
        assert!(!manual.preload);
        assert_eq!(manual.native_model().unwrap(), Some(&model));
        speech.tts.enabled = false;
        let disabled = Selection::read(&speech, AiService::Tts);
        assert_ne!(manual, disabled);
        assert_eq!(disabled.native_model().unwrap(), None);
        speech.tts.enabled = true;
        speech.tts.local_auto_load = true;
        let automatic = Selection::read(&speech, AiService::Tts);
        assert!(automatic.preload);
        assert_eq!(automatic.native_model().unwrap(), Some(&model));
    }

    #[test]
    fn execution_preferences_are_scoped_to_the_selected_worker() {
        use crate::ai_runtime::native_model::NativeBackend;
        use crate::settings::{AppSettings, WorkerExecutionPreference};
        let mut settings = AppSettings::initial_profile();
        settings.speech.tts.enabled = true;
        settings.speech.tts.backend = TtsBackend::Local;
        settings
            .speech
            .select_model(
                AiService::Tts,
                Some(SpeechModelReference::rust("shared", "silero-tts")),
            )
            .unwrap();
        let cpu = WorkerExecutionPreference {
            backend: NativeBackend::Cpu,
            gpu: None,
        };
        let cuda = WorkerExecutionPreference {
            backend: NativeBackend::Cuda,
            gpu: None,
        };
        settings
            .native_workers
            .set("silero-tts".into(), "shared".into(), cpu);
        let before = Selection::from_profile(&settings, AiService::Tts);
        assert_eq!(before.execution, Some(cpu));
        settings
            .native_workers
            .set("f5-tts".into(), "shared".into(), cuda);
        assert_eq!(Selection::from_profile(&settings, AiService::Tts), before);
        settings
            .native_workers
            .set("silero-tts".into(), "shared".into(), cuda);
        assert_eq!(
            Selection::from_profile(&settings, AiService::Tts).execution,
            Some(cuda)
        );
    }

    #[test]
    fn disabled_asr_keeps_selection_without_activation() {
        let mut speech = SpeechSettings::default();
        let model = SpeechModelReference::rust("native", "a".repeat(64));
        speech
            .select_model(AiService::Asr, Some(model.clone()))
            .unwrap();
        assert_eq!(
            Selection::read(&speech, AiService::Asr)
                .native_model()
                .unwrap(),
            None
        );
        speech.asr.enabled = true;
        assert_eq!(
            Selection::read(&speech, AiService::Asr)
                .native_model()
                .unwrap(),
            Some(&model)
        );
        speech.asr.enabled = false;
        assert_eq!(speech.model_for(AiService::Asr), Some(model));
        assert_eq!(
            Selection::read(&speech, AiService::Asr)
                .native_model()
                .unwrap(),
            None
        );
    }

    #[test]
    fn legacy_selection_is_not_activated_or_substituted() {
        let mut speech = SpeechSettings::default();
        speech.asr.enabled = true;
        assert!(
            Selection::read(&speech, AiService::Asr)
                .native_model()
                .is_err()
        );
        speech.asr_model = Some(SpeechModelReference::python("legacy"));
        assert!(
            Selection::read(&speech, AiService::Asr)
                .native_model()
                .is_err()
        );
        let model = SpeechModelReference::rust("native", "a".repeat(64));
        speech
            .select_model(AiService::Asr, Some(model.clone()))
            .unwrap();
        assert_eq!(
            Selection::read(&speech, AiService::Asr)
                .native_model()
                .unwrap(),
            Some(&model)
        );
        speech.select_model(AiService::Asr, None).unwrap();
        assert_eq!(
            Selection::read(&speech, AiService::Asr)
                .native_model()
                .unwrap(),
            None
        );
    }
}
