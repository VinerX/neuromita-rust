use std::{path::PathBuf, sync::Arc, thread, time::Duration};

use super::background_jobs::BackgroundJobs;
#[cfg(feature = "rune-ui")]
use super::contracts::*;
#[cfg(not(feature = "rune-ui"))]
pub use super::contracts::*;
use super::native_jobs::NativeJobs;
use super::observations::{
    CoreViewInputs, CoreViews, DirectViews, ViewDemand, character_debug_snapshot,
};
use super::{
    beat_jobs::BeatJobs, dataset::DatasetJobs, speech_jobs::SpeechTasks, updater_jobs::UpdaterJobs,
};
use super::{
    cloud_tasks::{CloudTasks, execute_telegram},
    game_tasks::GameTasks,
};
use super::{
    command_bus::{DesktopCommands, Inboxes, serve_models, serve_telegram},
    native_control::NativeControl,
};
use super::{conversation_tasks::ConversationTasks, media_tasks::MediaTasks};
use super::{inventory_jobs::InventoryJobs, memory_jobs::MemoryJobs, preset_jobs::PresetJobs};
use neuromita::{
    app::ApplicationLifecycle,
    character::CharacterId,
    presentation::GuiPresenter,
    settings::{SettingsError, Volume},
    telegram_admin::TelegramAdmin,
    telegram_voice::DynamicTelegramVoice,
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[cfg(not(feature = "rune-ui"))]
pub use super::chat_fence;

pub(crate) fn transition_requested() -> bool {
    std::env::var_os("NEUROMITA_TEST_OPERATION").is_some()
        || std::env::var_os("NEUROMITA_TEST_SAVE_ROOT").is_some()
}

pub(crate) fn unity_launch_request(
    transition: bool,
    address: Option<std::net::SocketAddr>,
) -> Option<neuromita::launcher::LaunchRequest> {
    let request = neuromita::launcher::LaunchRequest::new();
    if !transition {
        return Some(request);
    }
    let endpoint = address?;
    let port = endpoint.port();
    if endpoint.ip() != std::net::Ipv4Addr::LOCALHOST
        || port < 1024
        || port == neuromita::app::standalone::GAME_LINK_PORT
    {
        return None;
    }
    Some(request.with_environment([("NEUROMITA_TRANSITION_PORT".into(), port.to_string().into())]))
}

#[test]
fn transition_launch_requires_a_bound_private_endpoint() {
    assert!(
        unity_launch_request(false, None)
            .unwrap()
            .environment
            .is_empty()
    );
    assert!(unity_launch_request(true, None).is_none());
    for address in ["127.0.0.1:0", "127.0.0.1:12345", "0.0.0.0:50505"] {
        assert!(unity_launch_request(true, Some(address.parse().unwrap())).is_none());
    }
    let request = unity_launch_request(true, Some("127.0.0.1:50505".parse().unwrap())).unwrap();
    assert_eq!(
        request.environment,
        vec![("NEUROMITA_TRANSITION_PORT".into(), "50505".into())]
    );
}

pub struct DesktopRuntime {
    pub(crate) game_link_address: std::sync::Arc<std::sync::OnceLock<std::net::SocketAddr>>,
    pub commands: DesktopCommands,
    stop: CancellationToken,
    thread: Option<thread::JoinHandle<()>>,
}

impl DesktopRuntime {
    #[cfg(test)]
    pub(crate) fn test_channel() -> (Self, mpsc::Receiver<Command>) {
        let (commands, receive) = DesktopCommands::capture();
        (
            Self {
                commands,
                stop: CancellationToken::new(),
                thread: None,
                game_link_address: Default::default(),
            },
            receive,
        )
    }

    pub fn spawn(
        directory: PathBuf,
        model: Option<String>,
        publish: impl Fn(Update) + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        Self::spawn_with_capture_source(
            directory,
            model,
            neuromita::video_capture::VideoCapture::for_desktop,
            publish,
        )
    }

    #[cfg(test)]
    pub(crate) fn spawn_with_capture(
        directory: PathBuf,
        model: Option<String>,
        capture: Option<neuromita::video_capture::VideoCapture>,
        publish: impl Fn(Update) + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        Self::spawn_with_capture_source(directory, model, move |_| capture, publish)
    }

    fn spawn_with_capture_source(
        directory: PathBuf,
        model: Option<String>,
        capture: impl FnOnce(&std::path::Path) -> Option<neuromita::video_capture::VideoCapture>
        + Send
        + 'static,
        publish: impl Fn(Update) + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        let (commands, mut receive) = DesktopCommands::split();
        let stop = CancellationToken::new();
        let stopped = stop.clone();
        let game_link_address = std::sync::Arc::new(std::sync::OnceLock::new());
        let link_address = game_link_address.clone();
        let thread = thread::Builder::new()
            .name("neuromita-desktop".into())
            .spawn(move || {
                let thread_started=std::time::Instant::now();
                tracing::info!(target: "neuromita::diagnostics::desktop", "desktop runtime thread started");
                let failure_reports: [std::sync::Mutex<(Option<std::time::Instant>, u64)>; 10] =
                    std::array::from_fn(|_| std::sync::Mutex::new((None, 0)));
                let publish = |update| {
                    let failure = match &update {
                        Update::Error(_) => Some((0, "core")),
                        Update::AdminError(_) => Some((1, "administration")),
                        #[cfg(feature = "rune-ui")]
                        Update::SettingsReceipt(_, Err(_)) | Update::RvcSelected(_, Err(_)) => Some((1, "administration")),
                        Update::WorkerCatalogError(_) => Some((2, "worker_catalog")),
                        Update::NativeError(_) => Some((3, "native_model")),
                        Update::ReleaseError(_) => Some((4, "release")),
                        Update::CharacterMemory(_, _, Err(_)) | Update::MemoryRecallResult(_, Err(_)) => Some((5, "memory")),
                        Update::ChatError(..) => Some((6, "conversation")),
                        #[cfg(feature = "rune-ui")]
                        Update::ChatReceipt(_, _, Err(_)) | Update::CaptureReceipt(_, _, Err(_))
                        | Update::RosterReceipt(_, _, Err(_)) | Update::ChangePreviewReceipt(_, _, Err(_))
                        | Update::ChangeDecisionReceipt(_, _, Err(_)) | Update::GroupActionError(..) => Some((6, "conversation")),
                        Update::InterfaceLanguageError(_) => Some((7, "localization")),
                        #[cfg(feature = "rune-ui")]
                        Update::CharacterProfileReceipt(_, _, Err(_)) => Some((8, "character")),
                        Update::GuideRejected { .. } => Some((9, "guide")),
                        _ => None,
                    };
                    if let Some((index, category)) = failure
                        && let Ok(mut state) = failure_reports[index].try_lock()
                    {
                        let now = std::time::Instant::now();
                        if state.0.is_none_or(|last| now.duration_since(last).as_secs() >= 5) {
                            let suppressed = state.1;
                            *state = (Some(now), 0);
                            tracing::warn!(target: "neuromita::diagnostics::desktop", category, suppressed,
                                "desktop operation reported a failure");
                        } else {
                            state.1 = state.1.saturating_add(1);
                        }
                    }
                    publish(update);
                };
                let capture = capture(&directory);
                match tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => {
                        let launch = DesktopLaunch {
                            directory,
                            initial_model: model,
                            capture,
                            thread_started,
                            link_address,
                        };
                        runtime.block_on(run(launch, receive, stopped, publish));
                        // Runtime drop otherwise waits indefinitely for detached blocking I/O.
                        runtime.shutdown_timeout(JOB_SHUTDOWN_GRACE);
                        tracing::info!(target: "neuromita::diagnostics::desktop", "desktop runtime thread finished");
                    }
                    Err(error) => {
                        receive.close_all(&publish);
                        publish(Update::Error(error.to_string()));
                        publish(Update::Stopped);
                    }
                }
            })?;
        Ok(Self {
            commands,
            stop,
            thread: Some(thread),
            game_link_address,
        })
    }
}

impl Drop for DesktopRuntime {
    fn drop(&mut self) {
        self.stop.cancel();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct DesktopLaunch {
    directory: PathBuf,
    initial_model: Option<String>,
    capture: Option<neuromita::video_capture::VideoCapture>,
    thread_started: std::time::Instant,
    link_address: Arc<std::sync::OnceLock<std::net::SocketAddr>>,
}

async fn run(
    launch: DesktopLaunch,
    mut receive: Inboxes,
    stop: CancellationToken,
    publish: impl Fn(Update) + Send + Sync,
) {
    let DesktopLaunch {
        directory,
        initial_model,
        capture,
        thread_started,
        link_address,
    } = launch;
    tracing::debug!(directory = %directory.display(), "desktop runtime thread started");
    let runtime_ready = thread_started.elapsed();
    publish(Update::Connecting);
    if let Ok(operation) = std::env::var("NEUROMITA_TEST_OPERATION") {
        use neuromita::preset_transfer::python_providers::TelegramReview;
        match TelegramReview::transition_draft(&directory, &operation) {
            Ok(None) => {}
            Ok(Some(draft)) => publish(Update::TransitionTelegram(Some(draft))),
            Err(_) => publish(Update::TransitionTelegram(None)),
        }
    }
    let telegram_voice = Arc::new(DynamicTelegramVoice::default());
    let telegram_admin = Arc::new(TelegramAdmin::new(
        directory.clone(),
        telegram_voice.clone(),
    ));
    let app = match neuromita::app::standalone::start_with_game_link_port(
        &directory,
        initial_model.as_deref(),
        telegram_voice.clone(),
        telegram_admin.clone(),
        capture,
        if cfg!(test) || transition_requested() {
            0
        } else {
            neuromita::app::standalone::GAME_LINK_PORT
        },
    )
    .await
    {
        Ok(app) => {
            tracing::debug!(server = %app.server().address(), "desktop application initialized");
            app
        }
        Err(error) => {
            publish(Update::Error(error));
            publish(Update::Stopped);
            receive.close_services(&publish);
            serve_offline_guide(&directory, &mut receive.input, &stop, &publish).await;
            return;
        }
    };
    if let Some(link) = app.game_link() {
        link_address.set(link.address()).unwrap();
        #[cfg(test)]
        eprintln!("Rune test GameLink {}", link.address());
    }
    let core_ready = thread_started.elapsed();
    publish(Update::Connected(app.server().address().to_string()));
    publish(Update::GraphCapability(
        app.presenter().graph.reindex_available().unwrap_or(false),
    ));
    let startup = StartupTimings {
        thread_started,
        runtime_ready,
        core_ready,
    };
    if let Err(error) = observe(&app, &directory, &mut receive, &stop, &publish, startup).await {
        receive.close_all(&publish);
        publish(Update::Error(error));
    }
    if let Err(error) = app.shutdown().await {
        publish(Update::Error(error.to_string()));
    }
    publish(Update::GraphCapability(false));
    publish(Update::Stopped);
}

async fn serve_offline_guide(
    directory: &std::path::Path,
    receive: &mut mpsc::Receiver<Command>,
    stop: &CancellationToken,
    publish: &impl Fn(Update),
) {
    loop {
        let command = tokio::select! {
            biased;
            () = stop.cancelled() => break,
            command = receive.recv() => command,
        };
        let Some(command) = command else { break };
        if let Command::ChangeGuide { request_id, change } = command {
            let directory = directory.to_owned();
            let operation = change.clone();
            let result = tokio::task::spawn_blocking(move || operation.persist_offline(&directory))
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result.map_err(|error| error.to_string()));
            match result {
                Ok(()) => publish(Update::GuidePersisted { request_id, change }),
                Err(error) => publish(Update::GuideRejected { request_id, error }),
            }
        } else if let Some(update) = super::command_bus::reject_queued(command) {
            publish(update);
        }
    }
    super::command_bus::close_inbox(receive, publish);
}

#[cfg(all(test, feature = "rune-ui"))]
#[tokio::test]
async fn offline_guide_retires_service_and_input_tickets_without_waiting_for_release() {
    let (sender, mut inboxes) = DesktopCommands::split();
    let stop = CancellationToken::new();
    let inspector = uuid::Uuid::new_v4();
    let model = uuid::Uuid::new_v4();
    let dataset = uuid::Uuid::new_v4();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let publish = |update| {
        if matches!(&update, Update::Dataset(id, Err(_)) if *id == dataset) {
            stop.cancel();
        }
        tx.send(update).unwrap();
    };
    let held = sender.speech_input().try_reserve().unwrap();
    sender
        .try_send(Command::CharacterInspector(
            inspector,
            CharacterId::Kind,
            InspectorAction::Read,
        ))
        .unwrap();
    sender
        .try_send(Command::Native(NativeCommand::CleanupNativeRuntime(model)))
        .unwrap();
    inboxes.close_services(&publish);
    assert!(!sender.is_closed());
    sender
        .try_send(Command::Dataset(
            dataset,
            dataset::Action::Refresh,
            Default::default(),
        ))
        .unwrap();
    sender
        .try_send(Command::RetryGuideChange { request_id: 17 })
        .unwrap();
    tokio::time::timeout(
        Duration::from_secs(2),
        serve_offline_guide(
            std::path::Path::new("unused"),
            &mut inboxes.input,
            &stop,
            &publish,
        ),
    )
    .await
    .unwrap();
    assert!(sender.is_closed());
    drop(held);
    assert!(matches!(rx.try_recv(), Ok(Update::NativeRuntimeCleaned(id, Err(_))) if id == model));
    assert!(
        matches!(rx.try_recv(), Ok(Update::CharacterInspector(id, CharacterId::Kind, Err(_))) if id == inspector)
    );
    assert!(matches!(rx.try_recv(), Ok(Update::Dataset(id, Err(_))) if id == dataset));
    assert!(matches!(
        rx.try_recv(),
        Ok(Update::GuideRejected { request_id: 17, .. })
    ));
    assert!(rx.try_recv().is_err());
}

#[cfg(feature = "rune-ui")]
async fn execute_settings_mutation(
    api: &GuiPresenter,
    telegram_refresh: &tokio::sync::Notify,
    mutation: SettingsMutation,
) -> Result<u64, String> {
    use super::administration::execute;
    use SettingsMutation as M;
    match mutation {
        M::Standard(revision, edit) => api
            .settings
            .save_standard(revision, edit)
            .await
            .map_err(|e| e.to_string())?,
        M::Visibility(area, on) => execute(api, Command::SectionVisibility(area, on))?,
        M::HidePrivate(on) => execute(api, Command::HidePrivate(on))?,
        M::Structured(mode) => execute(api, Command::StructuredDisplay(mode))?,
        M::Tts(revision, value) => {
            execute(api, Command::SaveTts(revision, value))?;
            // Refreshing the voice provider is a separate effect, not a settings-write receipt.
            telegram_refresh.notify_one();
        }
        M::VoiceInLauncher(on) => execute(api, Command::VoiceInLauncher(on))?,
        M::VoiceInGame(on) => execute(api, Command::VoiceInGame(on))?,
        M::Volume(value) => Volume::new(value)
            .map_err(SettingsError::from)
            .and_then(|v| api.conversation.set_volume(v))
            .map_err(|e| e.to_string())?,
        M::EnableAsr(revision) => api
            .settings
            .enable_asr_at(revision)
            .map_err(|e| e.to_string())?,
        M::DisableAsr => api
            .settings
            .set_asr_enabled(false)
            .map_err(|e| e.to_string())?,
        M::Asr(revision, value, language) => {
            execute(api, Command::SaveAsr(revision, value, language))?
        }
    }
    // Observe at least this authoritative revision before unlocking the editor. A later external
    // write may supersede the requested value, so value equality alone is not acknowledgement.
    api.settings
        .snapshot()
        .map(|snapshot| snapshot.revision)
        .map_err(|e| e.to_string())
}

async fn persist_desktop_edit(
    api: &GuiPresenter,
    #[cfg_attr(not(feature = "rune-ui"), allow(unused_variables))]
    telegram_refresh: &tokio::sync::Notify,
    command: Command,
) -> Option<Update> {
    Some(match command {
        #[cfg(feature = "rune-ui")]
        Command::SettingsEdit(ticket, edit) => Update::SettingsReceipt(
            ticket,
            execute_settings_mutation(api, telegram_refresh, edit).await,
        ),
        Command::PresetEditor(ticket, action) => {
            let result = super::administration::edit_preset(api, action).await;
            Update::PresetEditor(ticket, result.map(Box::new))
        }
        Command::SetLocalControlEnabled(enabled) => {
            let error = api
                .settings
                .set_local_control_enabled(enabled)
                .await
                .err()?;
            Update::AdminError(error.to_string())
        }
        Command::SetInterfaceLanguage(language) => {
            match api.settings.interface.save_language(language.clone()).await {
                Ok(()) => Update::InterfaceLanguage(language),
                Err(error) => Update::InterfaceLanguageError(error.to_string()),
            }
        }
        Command::CharacterHistoryAction(ticket, character, action) => {
            let result = super::administration::character_history_action(
                &api.conversation,
                character,
                action,
            )
            .await;
            Update::CharacterHistoryAction(ticket, character, result)
        }
        _ => Update::AdminError("Unexpected persistence command".into()),
    })
}

async fn await_desktop_command_until_stop(
    stop: &CancellationToken,
    command: impl std::future::Future<Output = ()>,
) -> bool {
    tokio::select! {
        biased;
        _ = stop.cancelled() => false,
        () = command => true,
    }
}

#[cfg(test)]
#[tokio::test]
async fn stopping_desktop_drops_an_admitted_attachment_command_without_late_publication() {
    let stop = CancellationToken::new();
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (late_tx, late_rx) = tokio::sync::oneshot::channel::<()>();
    let published = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let task_stop = stop.clone();
    let publish = published.clone();
    let task = tokio::spawn(async move {
        await_desktop_command_until_stop(&task_stop, async move {
            started_tx.send(()).unwrap();
            late_rx.await.unwrap();
            publish.store(true, std::sync::atomic::Ordering::SeqCst);
        })
        .await
    });
    started_rx.await.unwrap();
    stop.cancel();
    assert!(!task.await.unwrap());
    assert!(late_tx.send(()).is_err());
    assert!(!published.load(std::sync::atomic::Ordering::SeqCst));
}

struct StartupTimings {
    thread_started: std::time::Instant,
    runtime_ready: Duration,
    core_ready: Duration,
}
impl StartupTimings {
    fn first_history(self, setup: Duration, admin: Duration, projection: Duration) {
        let total = self.thread_started.elapsed();
        let phases = format!(
            "runtime_us={} core_us={} setup_us={} admin_us={} auxiliary_us={} history_us={} total_us={}",
            self.runtime_ready.as_micros(),
            (self.core_ready - self.runtime_ready).as_micros(),
            (setup - self.core_ready).as_micros(),
            (admin - setup).as_micros(),
            (projection - admin).as_micros(),
            (total - projection).as_micros(),
            total.as_micros()
        );
        tracing::info!(target:"neuromita::diagnostics::desktop", %phases, "first conversation snapshot ready");
        #[cfg(test)]
        if std::env::var_os("NEUROMITA_TEST_STARTUP_COPY").is_some() {
            eprintln!("startup {phases}");
        }
    }
}

const LIVENESS_INTERVAL: Duration = Duration::from_secs(5);
const JOB_SHUTDOWN_GRACE: Duration = Duration::from_secs(5);

#[cfg(all(test, feature = "rune-ui"))]
pub(crate) async fn observe_test_app(
    app: &ApplicationLifecycle,
    directory: &std::path::Path,
    stop: &CancellationToken,
    publish: impl Fn(Update),
) -> Result<(), String> {
    let (_commands, mut inboxes) = DesktopCommands::split();
    let startup = StartupTimings {
        thread_started: std::time::Instant::now(),
        runtime_ready: Duration::ZERO,
        core_ready: Duration::ZERO,
    };
    observe(app, directory, &mut inboxes, stop, &publish, startup).await
}

async fn observe(
    app: &ApplicationLifecycle,
    directory: &std::path::Path,
    inboxes: &mut Inboxes,
    stop: &CancellationToken,
    publish: &impl Fn(Update),
    startup: StartupTimings,
) -> Result<(), String> {
    let administration = app.presenter();
    let native_owner = administration
        .native_hub
        .as_ref()
        .ok_or("desktop has no NativeHub Presenter")?;
    let control = NativeControl {
        owner: native_owner.clone(),
        settings: administration.settings.clone(),
    };
    let shutdown = stop.child_token();
    let telegram = administration
        .telegram
        .as_ref()
        .ok_or("Telegram Presenter is not configured")?;
    let telegram_refresh = tokio::sync::Notify::new();
    let input = observe_input(
        app,
        directory,
        InputQueues {
            receive: &mut inboxes.input,
            telegram_refresh: &telegram_refresh,
            #[cfg(feature = "rune-ui")]
            inspector_inbox: &mut inboxes.inspector,
        },
        &shutdown,
        publish,
        startup,
        native_owner,
    );
    let (main, models, account, (), ()) = tokio::join!(
        async {
            let result = input.await;
            shutdown.cancel();
            result
        },
        async {
            let result = serve_models(
                &mut inboxes.models,
                async |cmd| control.execute(cmd, publish).await,
                async || control.reconcile_worker(publish).await,
                LIVENESS_INTERVAL,
                &shutdown,
                JOB_SHUTDOWN_GRACE,
                publish,
            )
            .await;
            if result.is_err() {
                shutdown.cancel();
            }
            result
        },
        async {
            let result = serve_telegram(
                &mut inboxes.telegram,
                &telegram_refresh,
                async |cmd| execute_telegram(telegram, cmd, publish).await,
                &shutdown,
                JOB_SHUTDOWN_GRACE,
                publish,
            )
            .await;
            if result.is_err() {
                shutdown.cancel();
            }
            result
        },
        super::command_bus::durable::serve(
            &mut inboxes.preferences,
            async |command| persist_desktop_edit(administration, &telegram_refresh, command).await,
            &shutdown,
            JOB_SHUTDOWN_GRACE,
            publish,
        ),
        super::command_bus::durable::serve(
            &mut inboxes.history,
            async |command| persist_desktop_edit(administration, &telegram_refresh, command).await,
            &shutdown,
            JOB_SHUTDOWN_GRACE,
            publish,
        ),
    );
    main.and(models).and(account)
}

struct InputQueues<'a> {
    receive: &'a mut mpsc::Receiver<Command>,
    telegram_refresh: &'a tokio::sync::Notify,
    #[cfg(feature = "rune-ui")]
    inspector_inbox: &'a mut mpsc::Receiver<Command>,
}

async fn observe_input(
    app: &ApplicationLifecycle,
    directory: &std::path::Path,
    queues: InputQueues<'_>,
    stop: &CancellationToken,
    publish: &impl Fn(Update),
    startup: StartupTimings,
    native_owner: &neuromita::presentation::NativeHubApi,
) -> Result<(), String> {
    let InputQueues {
        receive,
        telegram_refresh,
        #[cfg(feature = "rune-ui")]
        inspector_inbox,
    } = queues;
    let administration = app.presenter();
    let mut cloud = CloudTasks::new(administration, publish)?;
    let mut direct_views = DirectViews::new(administration);
    let _ = administration.releases.refresh();
    let presenter = &administration.conversation;
    let mut media = MediaTasks::new(administration);
    use super::character_reads::{CharacterReads, ReadTicket};
    let mut character_reads = CharacterReads::new();
    #[cfg(feature = "rune-ui")]
    let mut inspector = super::inspector_jobs::InspectorJobs::new(inspector_inbox);
    let mut preset_checks = PresetJobs::new(administration.presets.clone());
    let mut update_jobs = UpdaterJobs::new(administration.updater.clone(), stop);
    let mut dataset_jobs = DatasetJobs::new(directory);
    let mut beat_jobs = BeatJobs::new(stop);
    media.publish(publish);
    let mut memories = MemoryJobs::new(administration, stop);
    cloud.telegram.initial(publish);
    let mut selected = administration.selection.observe();
    let mut conversation = ConversationTasks::new(administration, *selected.borrow_and_update());
    let current = conversation.scope().selection;
    #[cfg(feature = "rune-ui")]
    let mut games = GameTasks::new(administration, app.game_link().cloned());
    #[cfg(not(feature = "rune-ui"))]
    let mut games = GameTasks::new(administration, current.character, app.game_link().cloned());
    let mut group_turns = administration.speech_chat.observe_group();
    publish(Update::Selection(current));
    let mut debug_character = CharacterId::Crazy;
    let mut requests = presenter.observe_requests();
    #[cfg(feature = "rune-ui")]
    let mut generation = super::game_generation::Cursor::default();
    let mut settings = administration
        .settings
        .observe()
        .map_err(|e| e.to_string())?;
    let catalog_preferences = |values: &neuromita::settings::AppSettings| {
        (
            values.speech.tts_model.clone(),
            values.speech.asr_model.clone(),
            values.speech.voice_set.clone(),
            values.speech.rvc_model.clone(),
            values.speech.tts_conversion.clone(),
            values.native_knowledge.clone(),
            values.native_workers.clone(),
            values.tensorrt.clone(),
        )
    };
    let mut observed_catalog_preferences = catalog_preferences(&settings.borrow().values);
    let mut presets = presenter.observe_presets();
    let mut selection = presenter.observe_selection().map_err(|e| e.to_string())?;
    let read_selection = selection.clone();
    let mut timeline_commits = presenter
        .observe_timeline_commits()
        .map_err(|e| e.to_string())?;
    let mut observed_timeline_selection = *selection.borrow();
    let mut microphone_test = administration.audio_input.observe_test();
    let mut draft_updates = administration.speech_chat.observe();
    let mut partial_updates = app.observe_partial_transcripts();
    #[cfg(feature = "rune-ui")]
    let mut speech_reviews = administration.speech_chat.observe_review();
    publish(Update::SpeechPartial(
        partial_updates.borrow_and_update().clone(),
    ));
    #[cfg(feature = "rune-ui")]
    publish(Update::SpeechReview(
        speech_reviews.borrow_and_update().clone(),
    ));
    publish(Update::SpeechDraft(
        draft_updates.borrow_and_update().clone(),
    ));
    let mut liveness = tokio::time::interval(LIVENESS_INTERVAL);
    let mut inventory = InventoryJobs::new(administration.audio_input.clone());
    let mut mcp_status = app.mcp_status();
    let mut mcp_watch_closed = false;
    publish(Update::Mcp(mcp_status.borrow_and_update().clone()));
    liveness.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut native_jobs = NativeJobs::new(
        native_owner.clone(),
        administration.settings.clone(),
        publish,
    );
    let mut speech_model_tasks = SpeechTasks::new();
    #[cfg(feature = "rune-ui")]
    let mut personal = super::personal_tasks::PersonalTasks::default();
    let mut background_jobs = BackgroundJobs::default();
    let mut core_views = CoreViews::default();
    let mut demand = ViewDemand::default();
    let mut speech_receipt = None;
    let publish_speech_selection = |ticket: uuid::Uuid, selector, result: Result<(), String>| {
        let snapshot = result.and_then(|()| {
            administration
                .settings
                .snapshot()
                .map(|settings| Box::new(settings.values.speech.clone()))
                .map_err(|error| error.to_string())
        });
        #[cfg(feature = "rune-ui")]
        publish(Update::SpeechSelectionAt(
            ticket,
            selector,
            snapshot.map(|_| ()),
        ));
        #[cfg(not(feature = "rune-ui"))]
        {
            let _ = ticket;
            publish(Update::SpeechSelection(selector, snapshot));
        }
    };
    direct_views.initial(publish);
    games.initial(publish);
    let setup = startup.thread_started.elapsed();
    let mut startup = Some(startup);
    let outcome = async { loop {
        // Drain notifications also after commands: select! may have consumed
        // a different ready input first, and a commit may have happened inline.
        if timeline_commits.has_changed().map_err(|_| "Timeline commit observation closed")? {
            timeline_commits.borrow_and_update();
            demand.timeline = true;
        }
        let timeline_selection = *selection.borrow_and_update();
        if timeline_selection != observed_timeline_selection {
            observed_timeline_selection = timeline_selection;
            media.clear(publish);
            demand.timeline = true;
        }
        let observed_settings = settings.borrow_and_update().clone();
        let force_conversation = demand.conversation;
        let model = requests.borrow_and_update().clone();
        #[cfg(feature = "rune-ui")]
        generation.observe(&model, |id| {
            administration.chat.trace(id)?.provider_response.as_ref()?.status
        }, publish);
        let changes = core_views.advance(CoreViewInputs {
            settings: observed_settings.clone(),
            presets_revision: presets.borrow_and_update().revision,
            requests_revision: model.revision,
            scope: conversation.scope(),
            group: group_turns.borrow_and_update().clone(),
            debug_character,
        }, std::mem::take(&mut demand), || presenter.current_fence(), || administration.prompt_folder.inventory().sets);
        if changes.settings {
            media.revoke_disabled(&observed_settings.values.capture, publish);
            let preferences = catalog_preferences(&observed_settings.values);
            if preferences != observed_catalog_preferences {
                observed_catalog_preferences = preferences;
                native_jobs.invalidate_catalog();
            }
        }
        if changes.administration {
            publish(core_views.administration(administration));
        }
        if let Some((ticket, selector, result)) = speech_receipt.take() {
            publish_speech_selection(ticket, selector, result);
        }
        let admin = startup.as_ref().map(|t| t.thread_started.elapsed());
        if changes.debug {
            publish(character_debug_snapshot(administration, debug_character).await);
        }
        #[cfg(feature = "rune-ui")]
        if changes.games { games.refresh(publish).await; }
        let projection = startup.as_ref().map(|t| t.thread_started.elapsed());
        if changes.conversation && let Some(update) = core_views.conversation(administration, conversation.scope(), force_conversation).await {
            if matches!(update, Update::Snapshot(..))
                && let (Some(t), Some(admin), Some(projection)) = (startup.take(), admin, projection)
            {
                t.first_history(setup, admin, projection);
            }
            publish(update);
        }
        native_jobs.drive();
        #[cfg(feature = "rune-ui")]
        let next_command = inspector.recv(receive, publish);
        #[cfg(not(feature = "rune-ui"))]
        let next_command = receive.recv();
        tokio::select! {
            biased;
            _ = stop.cancelled() => {
                return Ok(());
            },
            Some(update) = async {
                #[cfg(feature = "rune-ui")]
                { personal.next().await }
                #[cfg(not(feature = "rune-ui"))]
                { std::future::pending::<Option<Update>>().await }
            } => publish(update),
            Some(update) = background_jobs.next() => publish(update),
            changed = mcp_status.changed(), if !mcp_watch_closed => {
                if changed.is_ok() { publish(Update::Mcp(mcp_status.borrow_and_update().clone())); }
                else { mcp_watch_closed = true; }
            },
            changed = cloud.telegram.changed() => cloud.telegram.publish_change(changed, publish),
            changed = selected.changed() => {
                changed.map_err(|_| "Chat selection observer closed")?;
                conversation.selection_changed(*selected.borrow_and_update());
                let value = conversation.scope().selection;
                media.clear(publish);
                publish(Update::Selection(value));
                let draft = administration.speech_chat.snapshot();
                if draft.selection == value { publish(Update::SpeechDraft(draft)); }
                #[cfg(feature = "rune-ui")]
                publish(Update::SpeechReview(speech_reviews.borrow_and_update().clone().filter(|r| r.selection == value)));
            },
            changed = group_turns.changed() => {
                changed.map_err(|_| "Group dialogue observation closed")?;
            },
            completed = media.next() => {
                media.complete(completed, publish);
            }
            update = character_reads.next(&read_selection) => {
                if let Some(update) = update { publish(update); }
            }
            checked = preset_checks.complete(), if preset_checks.busy() => {
                if let Some(update) = checked { publish(update); }
            }
            result = update_jobs.complete(), if update_jobs.busy() => {
                if let Some(update) = result { publish(update); }
            }
            update = beat_jobs.next(), if beat_jobs.busy() => {
                if let Some(update) = update { publish(update); }
            }
            result = dataset_jobs.complete(), if dataset_jobs.busy() => {
                if let Some(update) = result { publish(update); }
            }
            command = next_command => {
                match command {
                Some(Command::Native(_)) => return Err("Model operation on desktop input queue".into()),
                Some(Command::Telegram(_)) => return Err("Telegram operation on desktop input queue".into()),
                Some(Command::GlobalMaintenance(ticket, intent)) => {
                    let owner = presenter.clone();
                    let root = directory.to_owned();
                    background_jobs.global_maintenance(ticket, move || match intent {
                        GlobalIntent::Preview(action) => owner.review_global(action).map(GlobalReceipt::Preview),
                        GlobalIntent::Confirm(review) => owner.confirm_global(review, &root).map(GlobalReceipt::Applied),
                    });
                },
                Some(Command::Profile(ticket, action)) => {
                    let settings = administration.settings.clone();
                    let native = native_owner.clone();
                    let presets = administration.presets.clone();
                    let remote = administration.remote_voice.clone();
                    background_jobs.profile(ticket, async move {
                        profile_action(action, &settings, &native, presets, remote).await
                    });
                },
                #[cfg(feature = "rune-ui")]
                Some(Command::SettingsEdit(..)) => return Err("Settings operation on desktop input queue".into()),
                Some(Command::CheckNativeUpdate(ticket)) => {
                    if let Some(update) = update_jobs.check(ticket) { publish(update); }
                },
                Some(Command::DownloadNativeUpdate(ticket)) => {
                    if let Some(update) = update_jobs.download(ticket) { publish(update); }
                },
                #[cfg(feature = "rune-ui")]
                Some(Command::PrepareNativeUpdate(ticket, review)) => {
                    if let Some(update) = update_jobs.prepare(ticket, review) { publish(update); }
                },
                Some(Command::BeatCache(ticket, index)) => {
                    if let Some(update) = beat_jobs.start(ticket, index, app.game_link().cloned()) { publish(update); }
                },
                Some(Command::CancelBeatIndex(ticket)) => beat_jobs.cancel(ticket),
                #[cfg(feature = "rune-ui")]
                Some(Command::RetryUnityReply(event)) => {
                    let result = app.game_link().ok_or_else(|| "GameLink stopped".to_owned())
                        .and_then(|link| link.retry_unity_reply(event.session, event.request.0));
                    if let Err(error) = result {
                        tracing::warn!(%error, "Unity retry rejected");
                        publish(Update::UnityRetryRejected(event));
                    }
                },
                Some(Command::Dataset(ticket, action, query)) => {
                    if let Some(update) = dataset_jobs.query(ticket, app.dataset_administration(), action, query) { publish(update); }
                },
                Some(Command::ExportDataset(ticket, format, path, directory, filters)) => {
                    if let Some(update) = dataset_jobs.export(ticket, app.dataset_administration(), format, path, directory, filters) { publish(update); }
                },
                Some(Command::CheckPreset(ticket, id, probe)) => preset_checks.check(ticket, id, probe),
                Some(Command::CancelPresetCheck(ticket)) => preset_checks.cancel(ticket),
                #[cfg(feature = "rune-ui")]
                Some(Command::SaveCharacterProfileAt(ticket, character, revision, edited)) => {
                    let result = super::administration::save_character_profile(administration, character, revision, edited);
                    publish(Update::CharacterProfileReceipt(ticket, character, result));
                },
                Some(Command::PresetEditor(..) | Command::SetLocalControlEnabled(_) |
                    Command::SetInterfaceLanguage(_) | Command::CharacterHistoryAction(..)) =>
                    return Err("Persistence operation on desktop input queue".into()),
                Some(Command::ChangeGuide { request_id, change }) => {
                    match administration.guide_persistence.change(change.clone()).await {
                        Ok(()) => publish(Update::GuidePersisted { request_id, change }),
                        Err(neuromita::presentation::GuideSaveError::Failed(error)) =>
                            publish(Update::GuideFailed { request_id, error }),
                        Err(neuromita::presentation::GuideSaveError::Rejected(error)) =>
                            publish(Update::GuideRejected { request_id, error }),
                    }
                },
                #[cfg(feature = "rune-ui")]
                Some(Command::Game(request)) => games.execute(request, publish).await,
                #[cfg(not(feature = "rune-ui"))]
                Some(Command::Chess(action)) => games.chess(conversation.scope().selection.character, action, publish).await,
                Some(Command::RetryGuideChange { request_id }) => {
                    match administration.guide_persistence.retry().await {
                        Ok(change) => publish(Update::GuidePersisted { request_id, change }),
                        Err(neuromita::presentation::GuideSaveError::Failed(error)) =>
                            publish(Update::GuideFailed { request_id, error }),
                        Err(neuromita::presentation::GuideSaveError::Rejected(error)) =>
                            publish(Update::GuideRejected { request_id, error }),
                    }
                },
                #[cfg(test)]
                Some(command @ (Command::ActivePreset(_) | Command::AssignAllPresets(..))) => {
                    match super::administration::execute(administration, command) {
                        Ok(()) => publish(Update::AdminSaved),
                        Err(error) => publish(Update::AdminError(error)),
                    }
                },
                Some(command @ (Command::MovePreset(..) | Command::VoiceInLauncher(_) | Command::VoiceInGame(_) | Command::SectionVisibility(..) | Command::HidePrivate(_) | Command::StructuredDisplay(_) | Command::SaveAsr(..))) => {
                    match super::administration::execute(administration, command) {
                        Ok(()) => publish(Update::AdminSaved),
                        Err(error) => publish(Update::AdminError(error)),
                    }
                },
                #[cfg(feature = "rune-ui")]
                Some(Command::SpeechSelectAt(ticket, selector)) => {
                    if let Some((ticket, selector, result)) = speech_model_tasks.start(ticket, selector, administration.settings.clone(), native_owner.clone()) { publish_speech_selection(ticket, selector, result); }
                },
                #[cfg(not(feature = "rune-ui"))]
                Some(Command::SelectSpeechModel(service, model)) => {
                    if let Some((ticket, selector, result)) = speech_model_tasks.start(uuid::Uuid::new_v4(), SpeechSelector::Model(service, model), administration.settings.clone(), native_owner.clone()) { publish_speech_selection(ticket, selector, result); }
                },
                #[cfg(not(feature = "rune-ui"))]
                Some(Command::SelectVoiceSet(selection)) => {
                    if let Some((ticket, selector, result)) = speech_model_tasks.start(uuid::Uuid::new_v4(), SpeechSelector::VoiceSet(selection), administration.settings.clone(), native_owner.clone()) { publish_speech_selection(ticket, selector, result); }
                },
                #[cfg(feature = "rune-ui")]
                Some(Command::VoiceSetAt(ticket, action)) => {
                    if let Some(update) = native_jobs.start_voice(ticket, action) { publish(update); }
                },
                #[cfg(not(feature = "rune-ui"))]
                Some(command @ (Command::RefreshVoiceSets | Command::PreviewVoiceSet(_) | Command::InstallVoiceSet(..) | Command::ImportVoiceSet(_) | Command::ExportVoiceSet(..))) => {
                    let action = match command {
                        Command::RefreshVoiceSets => VoiceSetAction::Refresh,
                        Command::ImportVoiceSet(path) => VoiceSetAction::Import(path),
                        Command::ExportVoiceSet(selection, path) => VoiceSetAction::Export(selection, path),
                        Command::PreviewVoiceSet(selection) => VoiceSetAction::Preview(selection),
                        Command::InstallVoiceSet(selection, confirmation) => VoiceSetAction::Install(selection, confirmation),
                        _ => unreachable!(),
                    };
                    if let Some(update) = native_jobs.start_voice(uuid::Uuid::new_v4(), action) { publish(update); }
                },
                #[cfg(not(feature = "rune-ui"))]
                Some(Command::SelectKnowledgeModel(service, model)) => {
                    if let Some(update) = native_jobs.start_worker(uuid::Uuid::new_v4(), HubWorkerAction::SelectKnowledge(service, model)) { publish(update); }
                },
                Some(Command::StartLocalTts) => {
                    match administration.ai_runtime.start_local_tts(&administration.settings) {
                        Ok(()) => publish(Update::AdminSaved),
                        Err(error) => publish(Update::AdminError(error)),
                    }
                },
                Some(Command::RestartAsrWorker) => {
                    tracing::info!(target: "neuromita::diagnostics::capture", "ASR restart requested");
                    if let Err(error) = administration.ai_runtime.restart_asr() {
                        tracing::warn!(target: "neuromita::diagnostics::capture", "ASR restart could not be scheduled");
                        publish(Update::AdminError(error));
                    }
                },
                Some(command @ Command::SaveTts(..)) => {
                    match super::administration::execute(administration, command) {
                        Ok(()) => { telegram_refresh.notify_one(); publish(Update::AdminSaved); }
                        Err(error) => publish(Update::AdminError(error)),
                    }
                },
                #[cfg(not(feature = "rune-ui"))]
                Some(Command::RemoteVoice(action)) => cloud.remote.remote_action(action, publish),
                #[cfg(feature = "rune-ui")]
                Some(Command::RemoteVoiceRequest(ticket, revision, action)) => cloud.remote.remote_request(ticket, revision, action, publish),
                #[cfg(not(feature = "rune-ui"))]
                Some(Command::SpeechSessionEnabled(enabled)) => media.speech_session_enabled(enabled, conversation.scope().selection, publish).await,
                #[cfg(not(feature = "rune-ui"))]
                Some(Command::ChatSpeechToggle(origin, enabled)) => media.chat_speech_toggle(origin, enabled, conversation.scope().selection, publish).await,
                #[cfg(feature = "rune-ui")]
                Some(Command::ChatSpeechToggle(ticket, origin, expected, enabled)) => media.chat_speech_toggle(ticket, origin, expected, enabled, conversation.scope().selection, publish).await,
                Some(Command::SpeechPushToTalk(pressed)) => media.speech_push_to_talk(pressed, publish).await,
                Some(Command::MicrophoneTest(enabled, backend, device)) => media.microphone_test(enabled, backend, device, publish).await,
                Some(Command::CheckWorkerUpdates(explicit)) => native_jobs.check_updates(explicit, publish),
                #[cfg(feature = "rune-ui")]
                Some(Command::HubWorkerAt(ticket, action)) => {
                    if let Some(update) = native_jobs.start_worker(ticket, action) { publish(update); }
                },
                #[cfg(not(feature = "rune-ui"))]
                Some(Command::BrowseWorkers(action)) => {
                    if let Some(update) = native_jobs.start_worker(uuid::Uuid::new_v4(), HubWorkerAction::Browse(action)) { publish(update); }
                },
                Some(Command::CancelWorkerRecipe(ticket)) => native_jobs.cancel_recipe(ticket),
                Some(Command::RefreshPromptCatalog) => {
                    demand.prompts = true;
                    demand.administration = true;
                },
                #[cfg(feature = "rune-ui")]
                Some(Command::CharacterInspector(ticket, character, action)) => {
                    let owner = presenter.clone();
                    let read = matches!(&action, InspectorAction::Read | InspectorAction::Events(_) | InspectorAction::Image(..));
                    let job = async move {
                        match action {
                            InspectorAction::Caption(fence, image, manual) => owner
                                .set_character_image_caption(character, fence, image, manual.as_deref())
                                .await.map(|()| InspectorOutcome::CaptionSaved),
                            InspectorAction::Read => owner.inspect_character_data(character).await.map(|s| InspectorOutcome::Snapshot(Box::new(s))).map_err(|e|e.to_string()),
                            InspectorAction::Events(target) => owner.inspect_character_events(character, target).await.map(|s| InspectorOutcome::Snapshot(Box::new(s))).map_err(|e|e.to_string()),
                            InspectorAction::Image(fence, image) => owner.read_character_image(character, fence, image).await.map(InspectorOutcome::Image),
                            InspectorAction::Export(path, bytes) => super::administration::publish_export(path, bytes, neuromita::presentation::character_inspector::EXPORT_LIMIT).await.map(InspectorOutcome::Exported),
                        }
                    };
                    if read {
                        character_reads.start(ReadTicket::Inspector(ticket, character), *selection.borrow(), async move {
                            Update::CharacterInspector(ticket, character, job.await)
                        });
                    } else if let Some(update) = inspector.start_write(ticket, character, job) {
                        publish(update);
                    }
                },
                Some(Command::ReadCharacterHistory(ticket, character, fence, offset)) => {
                    let owner = presenter.clone();
                    character_reads.start(ReadTicket::History(ticket, character), *selection.borrow(), async move {
                        let page = owner.character_history_page(character, fence, offset).await.map(Box::new).map_err(|error| error.to_string());
                        Update::CharacterHistory(ticket, character, page)
                    });
                },
                Some(Command::DebugSelect(id)) => {
                    debug_character = id;
                    demand.debug = true;
                },
                Some(Command::OpenPromptFolder(character)) => {
                    if let Err(error) = administration.prompt_folder.open(character) {
                        publish(Update::AdminError(error));
                    }
                },
                Some(Command::RefreshHardware) => inventory.refresh_hardware(),
                Some(Command::RefreshSpeechInventory) => {
                    inventory.refresh_devices(publish).await;
                    native_jobs.invalidate_catalog();
                },
                Some(Command::RefreshReleases) => {
                    if let Err(error) = administration.releases.refresh() { publish(Update::ReleaseError(error.to_string())); }
                },
                None => {
                    return Ok(());
                },
                Some(Command::CharacterMemory(ticket, character, action)) => memories.character_memory(ticket, character, action, publish).await,
                #[cfg(test)]
                Some(Command::MemoryEdit(edit_id, expected, commands)) => memories.edit(edit_id, expected, commands, publish).await,
                Some(Command::MemoryRecall(request_id, character, memory_id, query)) => memories.recall(request_id, character, memory_id, query),
                #[cfg(feature = "rune-ui")]
                Some(Command::PreviewAt(ticket, origin, fence, operation)) => conversation.preview_at(ticket, origin, fence, operation, publish).await,
                #[cfg(feature = "rune-ui")]
                Some(Command::DecideChangeAt(ticket, origin, confirm)) => conversation.decide_change_at(ticket, origin, confirm, publish),
                #[cfg(feature = "rune-ui")]
                Some(Command::ReplayVoice(ticket, origin, fence, event, stop)) => {
                    let chat = administration.speech_chat.clone();
                    background_jobs.replay_voice(ticket, origin, async move {
                        tokio::select! {
                            biased;
                            _ = stop.cancelled() => Ok(()),
                            result = chat.replay_voice(origin.selection(), fence, event) => result,
                        }
                    });
                },
                #[cfg(feature = "rune-ui")]
                Some(Command::ReadReplyText(ticket, selection, event, request, compact)) => {
                    let history = administration.conversation.clone();
                    background_jobs.reply_text(ticket, event, history.reply_text_when_ready(selection, event, request, compact));
                },
                #[cfg(feature = "rune-ui")]
                Some(Command::ReadMessageImage(origin, fence, event, part, ticket)) => conversation.read_message_image(origin, fence, event, part, ticket, publish).await,
                #[cfg(feature = "rune-ui")]
                Some(Command::RemoveArchiveCopy(ticket,copy)) => {
                    let chat = administration.chat.clone();
                    background_jobs.remove_archive_copy(ticket, async move {
                        chat.remove_archive_copy(copy).await.is_ok()
                    });
                },
                #[cfg(feature = "rune-ui")]
                Some(Command::FailedRequestDiagnostics(origin, ticket, target)) => {
                    conversation.failed_request_diagnostics(origin, ticket, target, app.game_link(), publish);
                },
                Some(Command::DiagnosticView(origin, ticket, request)) => conversation.diagnostic_view(origin, ticket, request, publish),
                #[cfg(test)]
                Some(Command::Select(origin, new_character)) => conversation.select(origin, new_character, publish).await,
                #[cfg(feature = "rune-ui")]
                Some(Command::SelectRoster(ticket, origin, roster)) => conversation.select_roster(ticket, origin, roster, publish).await,
                #[cfg(feature = "rune-ui")]
                Some(Command::CancelGroup(origin, attempt)) => conversation.cancel_group(origin, attempt, publish).await,
                #[cfg(feature = "rune-ui")]
                Some(Command::Personal(ticket, action)) => {
                    personal.start(administration.conversation.clone(), administration.personal_sandbox.clone(), administration.speech_chat.clone(), ticket, action);
                }
                Some(Command::Refresh) => { demand.conversation = true; },
                #[cfg(feature = "rune-ui")]
                Some(Command::EditDraft(origin, ticket, text)) => conversation.edit_draft(origin, ticket, text, publish).await,
                #[cfg(feature = "rune-ui")]
                Some(Command::ResolveSpeechReview(origin, revision, text)) => conversation.resolve_speech_review(origin, revision, text, publish).await,
                #[cfg(feature = "rune-ui")]
                Some(Command::SubmitChat(ticket, origin, submission)) => {
                    if !await_desktop_command_until_stop(stop, conversation.submit_chat(ticket, origin, submission, publish)).await {
                        return Ok(());
                    }
                },
                #[cfg(feature = "rune-ui")]
                Some(Command::CaptureAt(ticket, origin, action)) => media.capture_at(ticket, origin, action, conversation.scope().selection, publish).await,
                Some(Command::Cancel(origin, id, source)) => conversation.cancel(origin, id, source, app.game_link(), publish),
                #[cfg(feature = "rune-ui")]
                Some(Command::RetryGroup(origin, attempt)) => conversation.retry_group(origin, attempt, publish).await,
                Some(Command::Retry(origin, id)) => conversation.retry(origin, id, publish).await,
                }
            },
            changed = cloud.remote.changed() => cloud.remote.publish_change(changed, publish)?,
            changed = partial_updates.changed() => {
                changed.map_err(|_| "Speech partial observation closed")?;
                publish(Update::SpeechPartial(partial_updates.borrow_and_update().clone()));
            },
            changed = async {
                #[cfg(feature = "rune-ui")]
                { speech_reviews.changed().await }
                #[cfg(not(feature = "rune-ui"))]
                { std::future::pending::<Result<(), tokio::sync::watch::error::RecvError>>().await }
            } => {
                changed.map_err(|_| "Speech review observation closed")?;
                #[cfg(feature = "rune-ui")]
                publish(Update::SpeechReview(speech_reviews.borrow_and_update().clone()));
            },
            changed = draft_updates.changed() => {
                changed.map_err(|_| "Speech draft Presenter observation closed")?;
                publish(Update::SpeechDraft(draft_updates.borrow_and_update().clone()));
            },
            Some(update) = memories.next(), if memories.busy() => publish(update),
            update = direct_views.changed() => {
                publish(update?);
            },
            result = games.connections_changed() => games.publish_connections(result, publish)?,
            result = microphone_test.changed() => {
                result.map_err(|_| "Microphone test observation closed")?;
                publish(Update::MicrophoneTestStatus(microphone_test.borrow_and_update().clone()));
            },
            result = requests.changed() => {
                result.map_err(|_| "Request observation closed")?;
            },
            result = settings.changed() => {
                result.map_err(|_| "Settings observation closed")?;
            },
            result = presets.changed() => { result.map_err(|_| "Preset observation closed")?; },
            result = timeline_commits.changed() => {
                result.map_err(|_| "Timeline commit observation closed")?;
                demand.timeline = true;
            },
            result = selection.changed() => {
                result.map_err(|_| "Timeline observation closed")?;
                demand.timeline = true;
            },
            Some(receipt) = speech_model_tasks.complete(), if speech_model_tasks.busy() => {
                demand.administration = true;
                speech_receipt = Some(receipt);
            },
            event = native_jobs.next() => native_jobs.apply(event, publish)?,
            update = inventory.next() => {
                if let Some(update) = update { publish(update); }
            },
            _ = liveness.tick() => {
                demand.prompts = true;
                inventory.scan_devices();
                direct_views.reconcile_runtime(publish).await;
            },
        }
    } }.await;
    receive.close();
    character_reads.shutdown(publish);
    preset_checks.shutdown(publish);
    if let Some((ticket, selector, result)) = speech_receipt.take() {
        publish_speech_selection(ticket, selector, result);
    }
    let background = async {
        tokio::join!(
            speech_model_tasks.shutdown(JOB_SHUTDOWN_GRACE, &publish_speech_selection),
            native_jobs.shutdown(JOB_SHUTDOWN_GRACE, publish),
            memories.shutdown(JOB_SHUTDOWN_GRACE, publish),
            background_jobs.shutdown(JOB_SHUTDOWN_GRACE, publish),
            update_jobs.shutdown(JOB_SHUTDOWN_GRACE, publish),
            beat_jobs.shutdown(JOB_SHUTDOWN_GRACE, publish),
            dataset_jobs.shutdown(JOB_SHUTDOWN_GRACE, publish),
        );
    };
    #[cfg(feature = "rune-ui")]
    tokio::join!(
        inspector.shutdown(JOB_SHUTDOWN_GRACE, publish),
        personal.shutdown(JOB_SHUTDOWN_GRACE, publish),
        background,
    );
    #[cfg(not(feature = "rune-ui"))]
    background.await;
    super::command_bus::close_inbox(receive, publish);
    outcome
}

async fn profile_action(
    action: ProfileAction,
    settings: &neuromita::presentation::SettingsPresenter,
    native: &neuromita::presentation::NativeHubApi,
    presets: neuromita::presentation::PresetsPresenter,
    remote: Option<neuromita::presentation::RemoteVoicePresenter>,
) -> Result<ProfileResult, String> {
    match action {
        ProfileAction::FishFolder(_)
        | ProfileAction::FishApply(_, _)
        | ProfileAction::TelegramFolder(_)
        | ProfileAction::TelegramPrepare(_) => tokio::task::spawn_blocking(move || {
            use neuromita::preset_transfer::python_providers::{FishReview, TelegramReview};
            let owner = || remote.as_ref().ok_or("Fish Audio unavailable".to_owned());
            match action {
                ProfileAction::FishFolder(root) => Ok(ProfileResult::FishReview(
                    FishReview::inspect(root, owner()?)?,
                    false,
                )),
                ProfileAction::FishApply(review, active) => {
                    review.apply(owner()?, active)?;
                    Ok(ProfileResult::FishApplied)
                }
                ProfileAction::TelegramFolder(root) => Ok(ProfileResult::TelegramReview(
                    TelegramReview::inspect(root)?,
                )),
                ProfileAction::TelegramPrepare(review) => {
                    Ok(ProfileResult::TelegramDraft(review.into_credentials()?))
                }
                _ => unreachable!(),
            }
        })
        .await
        .map_err(|_| "Provider profile operation failed".to_owned())?,
        ProfileAction::CatalogFolder(root) => {
            let review = tokio::task::spawn_blocking(move || presets.preview_python_presets(root))
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())?;
            Ok(ProfileResult::CatalogReview(Box::new(review)))
        }
        ProfileAction::CatalogApply(review) => {
            let undo = tokio::task::spawn_blocking(move || presets.apply_python_presets(*review))
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())?;
            Ok(ProfileResult::CatalogApplied(Box::new(undo)))
        }
        ProfileAction::CatalogUndo(undo) => {
            tokio::task::spawn_blocking(move || presets.undo_python_presets(*undo))
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())?;
            Ok(ProfileResult::CatalogReverted)
        }
        ProfileAction::PythonVoiceFolder(path) => {
            let current = settings.snapshot().map_err(|e| e.to_string())?;
            let review = tokio::task::spawn_blocking(move || {
                neuromita::settings::PythonFolderReview::inspect_voice(path, &current)
            })
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
            Ok(ProfileResult::PythonReview(Box::new(review)))
        }
        ProfileAction::PythonFolder(path) => {
            let current = settings.snapshot().map_err(|e| e.to_string())?;
            let review = tokio::task::spawn_blocking(move || {
                neuromita::settings::PythonFolderReview::inspect(path, &current)
            })
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
            Ok(ProfileResult::PythonReview(Box::new(review)))
        }
        ProfileAction::PythonApply(review) => {
            let undo = settings
                .apply_python_folder(*review)
                .await
                .map_err(|e| e.to_string())?;
            Ok(ProfileResult::PythonApplied(Box::new(undo)))
        }
        ProfileAction::PythonUndo(undo) => {
            settings
                .undo_python_folder(*undo)
                .await
                .map_err(|e| e.to_string())?;
            Ok(ProfileResult::PythonReverted)
        }
        ProfileAction::Export(path, requirements) => {
            let profile = settings
                .export_profile(requirements)
                .map_err(|e| e.to_string())?;
            tokio::task::spawn_blocking(move || profile.save_profile_copy(&path))
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())?;
            Ok(ProfileResult::Exported)
        }
        ProfileAction::Preview(path) => {
            let expected = settings.snapshot().map_err(|e| e.to_string())?.revision;
            let profile = tokio::task::spawn_blocking(move || {
                use std::io::Read;
                let mut bytes = Vec::new();
                std::fs::File::open(path)
                    .map_err(|e| e.to_string())?
                    .take(4_194_305)
                    .read_to_end(&mut bytes)
                    .map_err(|e| e.to_string())?;
                if bytes.len() > 4_194_304 {
                    return Err("Profile exceeds 4 MiB".to_owned());
                }
                neuromita::settings::SettingsTransfer::decode(&bytes).map_err(|e| e.to_string())
            })
            .await
            .map_err(|e| e.to_string())??;
            let review = settings.review_profile(&profile, Some(native)).await?;
            Ok(ProfileResult::Preview(expected, Box::new(profile), review))
        }
        ProfileAction::Apply(expected, profile) => {
            settings
                .apply_profile(expected, *profile)
                .await
                .map_err(|e| e.to_string())?;
            Ok(ProfileResult::Applied)
        }
    }
}
