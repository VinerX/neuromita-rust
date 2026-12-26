use super::super::{
    game_windows::{Kind, Windows},
    settings_state::Tab,
};
use super::*;
use crate::desktop_common::{
    contracts::capture::View,
    contracts::{
        HubWorkerAction, NativeCommand, SpeechSelector, VoiceSetAction, VoiceSetUpdate,
        WorkerBrowserUpdate,
    },
};
use neuromita::{
    ai_runtime::{
        AiService,
        runtime_status::{LoadedModel, RecoveryAttempts, RuntimePhase, ServiceRuntimeStatus},
        speech::{AsrCapabilities, AsrStreamingCapability},
    },
    audio::{
        controller::{SpeechSessionPhase, SpeechSessionSnapshot},
        input_catalog::AudioInputDevice,
    },
    settings::{SettingsArea, SpeechModelReference},
};
use rune::{Env, Runtime};

fn runtime(mut state: State) -> Runtime<State> {
    state
        .settings
        .get_or_insert_with(super::super::settings_state::fixture);
    let mut rt = Runtime::new(
        state,
        super::super::view,
        (1440.0, 900.0),
        Env::new(true, 1.0),
    );
    rt.add_font(include_bytes!("../../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice());
    settle(&mut rt);
    rt
}
fn settle(rt: &mut Runtime<State>) {
    rt.frame(0.016);
    rt.settle_all();
    rt.frame(0.016);
}
fn publish(rt: &mut Runtime<State>, update: Update) {
    rt.update_if(|s, tx| s.apply_rendered(update, tx));
    rt.frame(0.016);
}
fn tab(rt: &mut Runtime<State>, tab: Tab) {
    rt.update_if(|s, _| {
        s.navigate(Page::Settings);
        s.select_settings_tab(tab);
        true
    });
    settle(rt);
}
fn contains(rt: &Runtime<State>, text: &str) -> bool {
    rt.elements()
        .iter()
        .any(|e| !e.exiting && e.text.as_deref().is_some_and(|t| t.contains(text)))
}

#[test]
fn game_generation_restored_without_previous_process_event_is_clickable_once() {
    use uuid::Uuid;
    let (mut state, mut rx) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    let mut rt = runtime(state);
    let binding = neuromita::game_link::UnityRetry {
        origin: Uuid::new_v4(),
        recipient: Uuid::new_v4(),
        failed: Uuid::new_v4(),
        restored_character: Some(neuromita::character::CharacterId::Kind),
    };
    publish(&mut rt, Update::UnityRetry(Some(binding)));
    settle(&mut rt);
    assert!(contains(&rt, "Добрая Мита") && contains(&rt, "Игра подтвердила запрос"));
    assert!(rx.try_recv().is_err());
    publish(&mut rt, Update::UnityRetry(None));
    settle(&mut rt);
    assert!(rt.find("game-generation-retry").is_none());
    assert!(rt.state.generation_error.is_none());
    publish(&mut rt, Update::UnityRetry(Some(binding)));
    settle(&mut rt);
    let (x, y) = rt.find("game-generation-retry").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    assert!(
        matches!(rx.try_recv().unwrap(), Command::RetryUnityReply(sent)
        if sent.session == binding.recipient && sent.request.0 == binding.failed)
    );
    assert!(rx.try_recv().is_err());
    assert!(rt.find("game-generation-retry").is_none());
}

#[test]
fn game_generation_retry_requires_exact_session_and_attempt() {
    use crate::desktop_common::contracts::{GameGeneration, GenerationIssue};
    use neuromita::request::RequestId;
    use uuid::Uuid;

    let (mut state, mut rx) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    let mut rt = runtime(state);
    let error = GameGeneration {
        character: neuromita::character::CharacterId::Kind,
        session: Uuid::new_v4(),
        request: RequestId(Uuid::new_v4()),
        issue: Some(GenerationIssue::Http(503)),
    };
    publish(&mut rt, Update::GameGeneration(error));
    for wrong in [
        None,
        Some((Uuid::new_v4(), error.request.0)),
        Some((error.session, Uuid::new_v4())),
    ] {
        publish(
            &mut rt,
            Update::UnityRetry(
                wrong.map(|(origin, failed)| neuromita::game_link::UnityRetry {
                    origin,
                    recipient: error.session,
                    failed,
                    restored_character: None,
                }),
            ),
        );
        settle(&mut rt);
        assert!(rt.find("game-generation-retry").is_none());
    }
    let recipient = Uuid::new_v4();
    publish(
        &mut rt,
        Update::UnityRetry(Some(neuromita::game_link::UnityRetry {
            origin: error.session,
            recipient,
            failed: error.request.0,
            restored_character: None,
        })),
    );
    settle(&mut rt);
    assert!(contains(&rt, "Добрая Мита") && contains(&rt, "Повторить ответ"));
    assert!(!contains(&rt, "Если игра на паузе"));
    let (x, y) = rt.find("game-generation-retry").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    assert!(rt.find("game-generation-retry").is_none());
    let error = GameGeneration {
        session: recipient,
        ..error
    };
    assert!(matches!(rx.try_recv().unwrap(), Command::RetryUnityReply(sent) if sent == error));
    assert!(rx.try_recv().is_err());
    publish(&mut rt, Update::UnityRetryRejected(error));
    assert!(
        rt.state
            .error
            .as_deref()
            .is_some_and(|e| e.contains("Не удалось повторить"))
    );
}

#[test]
fn game_generation_lower_status_localizes_dismisses_and_recovers_by_session() {
    use crate::desktop_common::contracts::{GameGeneration, GenerationIssue};
    use neuromita::request::RequestId;
    use uuid::Uuid;

    let (mut state, _rx) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    let mut rt = runtime(state);
    let failure = GameGeneration {
        character: neuromita::character::CharacterId::Kind,
        session: Uuid::new_v4(),
        request: RequestId(Uuid::new_v4()),
        issue: Some(GenerationIssue::Http(503)),
    };
    publish(&mut rt, Update::GameGeneration(failure));
    settle(&mut rt);
    assert!(contains(&rt, "HTTP 503") && contains(&rt, "Повторите позже"));
    let (rect, _) = rt.presented("game-generation-status").unwrap();
    assert!(rect[1] > 800.0 && rect[1] + rect[3] <= 900.5, "{rect:?}");
    assert!(rt.state.error.is_none());
    rt.update_if(|s, _| {
        s.locale = LocaleId::english();
        s.navigate(Page::Sandbox);
        true
    });
    settle(&mut rt);
    assert!(contains(&rt, "Retry later"));
    publish(
        &mut rt,
        Update::UnityRetry(Some(neuromita::game_link::UnityRetry {
            origin: failure.session,
            recipient: failure.session,
            failed: failure.request.0,
            restored_character: None,
        })),
    );
    settle(&mut rt);
    assert!(rt.find("game-generation-retry").is_some());
    super::api_acceptance::Screenshots::new().capture(&mut rt, "sandbox-http-retry");
    let (status, _) = rt.presented("game-generation-status").unwrap();
    let (input, _) = rt.presented("chat-input").unwrap();
    assert!(status[1] + status[3] <= input[1], "{status:?} {input:?}");
    let recovered = GameGeneration {
        request: RequestId(Uuid::new_v4()),
        issue: None,
        ..failure
    };
    publish(
        &mut rt,
        Update::GameGeneration(GameGeneration {
            session: Uuid::new_v4(),
            ..recovered
        }),
    );
    assert_eq!(rt.state.generation_error, Some(failure));
    let (x, y) = rt.find("game-generation-dismiss").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    assert!(rt.state.generation_error.is_none());
    publish(
        &mut rt,
        Update::GameGeneration(GameGeneration {
            request: RequestId(Uuid::new_v4()),
            ..failure
        }),
    );
    assert!(rt.state.generation_error.is_some());
    publish(&mut rt, Update::GameGeneration(recovered));
    settle(&mut rt);
    assert!(rt.find("game-generation-status").is_none());
}

#[test]
fn rune_reactivity_runtime_observation_is_consumer_specific() {
    let mut rt = runtime(State::fixture());
    let mut snapshot = RuntimeSnapshot::default();
    let initial = rt.stats.rebuilds;
    for i in 0..4 {
        snapshot.services.insert(
            AiService::Asr,
            ServiceRuntimeStatus {
                phase: RuntimePhase::Starting,
                generation: Some(uuid::Uuid::new_v4()),
                pending_model: Some(format!("model {i}")),
                ..Default::default()
            },
        );
        publish(&mut rt, Update::RuntimeStatus(snapshot.clone()));
        assert_eq!(rt.stats.rebuilds, initial);
    }
    assert_eq!(rt.state.engine_ui.runtime_status, snapshot);
    assert!(rt.state.engine_ui.runtime_observed);
    tab(&mut rt, Tab::Section(SettingsArea::AiEngine));
    assert!(contains(&rt, "model 3"));
    let before = rt.stats.rebuilds;
    let generation = uuid::Uuid::new_v4();
    snapshot
        .services
        .get_mut(&AiService::Asr)
        .unwrap()
        .generation = Some(generation);
    publish(&mut rt, Update::RuntimeStatus(snapshot.clone()));
    assert_eq!(
        rt.stats.rebuilds, before,
        "invisible generation rebuilt Engine"
    );
    snapshot.services.get_mut(&AiService::Asr).unwrap().recovery = Some(RecoveryAttempts {
        generation,
        attempted: 1,
        maximum: 3,
        exhausted: false,
    });
    publish(&mut rt, Update::RuntimeStatus(snapshot.clone()));
    assert!(
        rt.stats.rebuilds > before,
        "visible recovery counters must reach Engine"
    );
    assert!(contains(&rt, "1/3"));
    let before = rt.stats.rebuilds;
    let generation = uuid::Uuid::new_v4();
    let asr = snapshot.services.get_mut(&AiService::Asr).unwrap();
    asr.generation = Some(generation);
    asr.recovery.as_mut().unwrap().generation = generation;
    publish(&mut rt, Update::RuntimeStatus(snapshot.clone()));
    assert_eq!(
        rt.stats.rebuilds, before,
        "generation alone must not rebuild Engine"
    );
    snapshot
        .services
        .get_mut(&AiService::Asr)
        .unwrap()
        .last_error = Some("visible engine fault".into());
    publish(&mut rt, Update::RuntimeStatus(snapshot.clone()));
    assert!(rt.stats.rebuilds > before);
    assert!(contains(&rt, "visible engine fault"));
    tab(&mut rt, Tab::Section(SettingsArea::Asr));
    assert!(contains(&rt, "1/3"));
    assert!(contains(&rt, "visible engine fault"));
    assert!(contains(&rt, "model 3"));
    let before = rt.stats.rebuilds;
    snapshot.services.insert(
        AiService::Embedding,
        ServiceRuntimeStatus {
            phase: RuntimePhase::Failed,
            last_error: Some("unrelated failure".into()),
            ..Default::default()
        },
    );
    publish(&mut rt, Update::RuntimeStatus(snapshot.clone()));
    assert_eq!(rt.stats.rebuilds, before);
    snapshot.services.insert(
        AiService::Asr,
        ServiceRuntimeStatus {
            phase: RuntimePhase::ModelReady,
            active_model: Some(LoadedModel {
                plugin_id: "runtime-test-asr".into(),
                asset_revision: None,
            }),
            asr_capabilities: Some(AsrCapabilities {
                streaming: Some(AsrStreamingCapability {
                    sample_rate_hz: 16000,
                    max_packet_samples: 1600,
                    max_utterance_samples: 32000,
                }),
            }),
            ..Default::default()
        },
    );
    publish(&mut rt, Update::RuntimeStatus(snapshot.clone()));
    assert!(
        rt.stats.rebuilds > before,
        "ASR model/capability changes must reach ASR settings"
    );
    assert!(contains(&rt, "runtime-test-asr"));
    tab(&mut rt, Tab::Section(SettingsArea::Voice));
    let before = rt.stats.rebuilds;
    snapshot.services.get_mut(&AiService::Asr).unwrap().phase = RuntimePhase::Failed;
    publish(&mut rt, Update::RuntimeStatus(snapshot.clone()));
    assert_eq!(rt.stats.rebuilds, before);
    snapshot.services.insert(
        AiService::Tts,
        ServiceRuntimeStatus {
            phase: RuntimePhase::Starting,
            ..Default::default()
        },
    );
    publish(&mut rt, Update::RuntimeStatus(snapshot.clone()));
    assert!(rt.stats.rebuilds > before);
    assert_eq!(rt.state.engine_ui.runtime_status, snapshot);
    let before = rt.stats.rebuilds;
    let tts = snapshot.services.get_mut(&AiService::Tts).unwrap();
    tts.phase = RuntimePhase::ModelReady;
    tts.active_model = Some(LoadedModel {
        plugin_id: "old-tts".into(),
        asset_revision: None,
    });
    tts.pending_model = Some("new-tts".into());
    tts.last_error = Some("candidate failed".into());
    tts.recovery = Some(RecoveryAttempts {
        generation,
        attempted: 3,
        maximum: 3,
        exhausted: true,
    });
    publish(&mut rt, Update::RuntimeStatus(snapshot.clone()));
    assert!(rt.stats.rebuilds > before);
    for value in ["old-tts", "new-tts", "candidate failed", "3/3"] {
        assert!(contains(&rt, value), "missing {value}");
    }
    let before = rt.stats.rebuilds;
    snapshot
        .services
        .get_mut(&AiService::Tts)
        .unwrap()
        .recovery
        .as_mut()
        .unwrap()
        .generation = uuid::Uuid::new_v4();
    publish(&mut rt, Update::RuntimeStatus(snapshot.clone()));
    assert_eq!(rt.stats.rebuilds, before);
    println!(
        "runtime: hidden and foreign observations, generation-only changes suppressed; visible recovery/error/model/phase changes retained"
    );
}

#[test]
fn rune_engine_worker_rendering_preserves_independent_failure_and_recovery() {
    let mut state = State::fixture();
    state.locale = neuromita::localization::LocaleId::english();
    let mut rt = runtime(state);
    tab(&mut rt, Tab::Section(SettingsArea::AiEngine));
    let mut snapshot = RuntimeSnapshot::default();
    let generation = uuid::Uuid::new_v4();
    let ready = |model: &str| ServiceRuntimeStatus {
        phase: RuntimePhase::ModelReady,
        active_model: Some(LoadedModel {
            plugin_id: model.into(),
            asset_revision: None,
        }),
        ..Default::default()
    };
    snapshot.services.insert(
        AiService::Embedding,
        ServiceRuntimeStatus {
            phase: RuntimePhase::WorkerRunning,
            ..Default::default()
        },
    );
    snapshot
        .services
        .insert(AiService::Reranker, ready("mock_reranker"));
    publish(&mut rt, Update::RuntimeStatus(snapshot.clone()));
    rt.update(|_, tx| {
        tx.scroll_into_view("engine-knowledge");
    });
    settle(&mut rt);
    assert!(contains(&rt, "Worker running"));
    assert!(contains(&rt, "mock_reranker"));
    assert!(!contains(&rt, "mock_embedding"));
    let raster = |rt: &mut Runtime<State>| {
        let instances = rt.instances().to_vec();
        crate::desktop::paint_probe::raster(rt, &instances, [1440, 900]).unwrap()
    };
    let initial = raster(&mut rt);
    snapshot.services.insert(
        AiService::Embedding,
        ServiceRuntimeStatus {
            phase: RuntimePhase::Failed,
            generation: Some(generation),
            last_error: Some("Python embedding worker exited: code 73".into()),
            recovery: Some(RecoveryAttempts {
                generation,
                attempted: 2,
                maximum: 2,
                exhausted: true,
            }),
            ..Default::default()
        },
    );
    publish(&mut rt, Update::RuntimeStatus(snapshot.clone()));
    settle(&mut rt);
    assert!(contains(&rt, "code 73"));
    assert!(contains(&rt, "Recovery exhausted (2/2)"));
    assert!(contains(&rt, "mock_reranker"));
    assert_eq!(
        rt.state
            .engine_ui
            .runtime_status
            .service(AiService::Reranker)
            .phase,
        RuntimePhase::ModelReady
    );
    let failed = raster(&mut rt);
    assert_ne!(initial, failed, "failure not rendered");
    snapshot
        .services
        .insert(AiService::Embedding, ready("mock_embedding"));
    publish(&mut rt, Update::RuntimeStatus(snapshot.clone()));
    settle(&mut rt);
    assert!(contains(&rt, "mock_embedding"));
    assert!(!contains(&rt, "code 73"));
    assert!(!contains(&rt, "Recovery exhausted"));
    assert!(contains(&rt, "mock_reranker"));
    assert_ne!(failed, raster(&mut rt), "recovery not rendered");
    let embedding = snapshot.services.get_mut(&AiService::Embedding).unwrap();
    embedding.pending_model = Some("new_embedding".into());
    embedding.last_error = Some("candidate failed".into());
    publish(&mut rt, Update::RuntimeStatus(snapshot));
    settle(&mut rt);
    for value in [
        "mock_embedding",
        "new_embedding",
        "candidate failed",
        "mock_reranker",
    ] {
        assert!(contains(&rt, value), "missing {value}");
    }
}

#[test]
fn rune_reactivity_background_catalog_and_receipts_reach_owners_without_root_rebuilds() {
    let mut state = State::fixture();
    state.preview = false;
    state.connection = Connection::Connected("fixture".into());
    let mut rt = runtime(state);
    let before = rt.stats.rebuilds;
    let device = AudioInputDevice {
        id: "device".into(),
        name: "background microphone".into(),
        backend: "test".into(),
    };
    let selector = SpeechSelector::Model(
        AiService::Asr,
        SpeechModelReference::rust("model", "package"),
    );
    let speech_ticket = uuid::Uuid::new_v4();
    rt.state
        .settings_ui
        .begin_speech_selection(speech_ticket, selector.clone());
    let updates = [
        Update::IndexedCatalog(Box::default()),
        Update::WorkerCatalogError("catalog unavailable".into()),
        Update::IndexedCatalog(Box::default()),
        Update::VoiceSetInventory(Err("voice inventory error".into())),
        Update::WorkerBrowserAt(
            uuid::Uuid::new_v4(),
            Ok(WorkerBrowserUpdate::UpdatesChecked),
        ),
        Update::VoiceSetAt(uuid::Uuid::new_v4(), Ok(VoiceSetUpdate::Requested)),
        Update::NativeDownloadStatus {
            summary: "Installing".into(),
            percent: 5,
            active: true,
            cancel_target: None,
        },
        Update::NativeDownloadStatus {
            summary: "Installed".into(),
            percent: 100,
            active: false,
            cancel_target: None,
        },
        Update::SpeechDevices(vec![device.clone()]),
        Update::SpeechSessionStatus(neuromita::audio::controller::SpeechSessionObservation {
            snapshot: SpeechSessionSnapshot {
                phase: SpeechSessionPhase::Failed,
                last_error: Some("capture failure".into()),
            },
            ..Default::default()
        }),
        Update::TelegramAuth {
            runtime: neuromita::telegram_admin::TelegramRuntime::Ready,
            phase: 3,
            status: "authorized".into(),
        },
        Update::RemoteVoiceObserved(neuromita::remote_voice::RemoteVoiceConfiguration {
            revision: 0,
            config: Default::default(),
            phase: "completed".into(),
            busy: false,
        }),
        Update::Hardware(neuromita::presentation::hardware::HardwareView {
            devices: vec![],
            errors: vec!["hardware observation".into()],
        }),
        Update::Mcp(neuromita::mcp::McpStatus {
            active: true,
            endpoint: "fixture endpoint".into(),
            error: None,
        }),
        Update::VideoCapture(View {
            available: true,
            cameras: vec!["background camera".into()],
            camera_ids: vec!["camera".into()],
            camera_inventory: uuid::Uuid::new_v4(),
            busy: false,
            frames: Arc::from([]),
            preview_id: None,
            preview_origin: None,
            status: "background capture".into(),
        }),
        Update::SpeechSelectionAt(speech_ticket, selector.clone(), Ok(())),
    ];
    for update in updates {
        publish(&mut rt, update);
        assert_eq!(rt.stats.rebuilds, before);
    }
    assert!(rt.state.model_catalog().loaded());
    assert!(!rt.state.model_catalog().catalog_observation().awaiting());
    assert!(
        rt.state
            .model_catalog()
            .catalog_observation()
            .error()
            .is_none()
    );
    assert!(
        matches!(rt.state.model_catalog().voice_inventory(), Some(Err(error)) if error == "voice inventory error")
    );
    assert!(!rt.state.hub.busy());
    assert_eq!(rt.state.speech.devices(), vec![device]);
    assert_eq!(rt.state.speech.session().phase, SpeechSessionPhase::Failed);
    assert_eq!(rt.state.telegram().phase(), 3);
    assert_eq!(rt.state.cloud_voice_ui.status(), "Голос воспроизведён");
    assert_eq!(
        rt.state.engine_ui.hardware.as_ref().unwrap().errors,
        ["hardware observation"]
    );
    assert_eq!(
        rt.state.capture_view().unwrap().cameras,
        ["background camera"]
    );
    tab(&mut rt, Tab::Mcp);
    assert!(contains(&rt, "fixture endpoint"));
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::Mcp(neuromita::mcp::McpStatus {
            active: false,
            endpoint: "new endpoint".into(),
            error: None,
        }),
    );
    assert!(rt.stats.rebuilds > before);
    assert!(contains(&rt, "new endpoint"));
    tab(&mut rt, Tab::Section(SettingsArea::Images));
    assert!(contains(&rt, "background capture"));
    let before = rt.stats.rebuilds;
    let previous = rt.state.capture_view().unwrap();
    let capture = View {
        available: previous.available,
        cameras: previous.cameras.clone(),
        camera_ids: previous.camera_ids.clone(),
        camera_inventory: previous.camera_inventory,
        busy: previous.busy,
        frames: previous.frames.clone(),
        preview_id: previous.preview_id,
        preview_origin: previous.preview_origin,
        status: "visible capture receipt".into(),
    };
    publish(&mut rt, Update::VideoCapture(capture));
    assert!(rt.stats.rebuilds > before);
    assert!(contains(&rt, "visible capture receipt"));
    rt.update_if(|s, _| {
        s.navigate(Page::Home);
        true
    });
    settle(&mut rt);
    let before = rt.stats.rebuilds;
    let ticket = uuid::Uuid::new_v4();
    rt.state
        .settings_ui
        .begin_speech_selection(ticket, selector.clone());
    publish(
        &mut rt,
        Update::SpeechSelectionAt(ticket, selector, Err("global selection failure".into())),
    );
    assert_eq!(rt.state.error.as_deref(), Some("global selection failure"));
    assert!(
        rt.stats.rebuilds > before,
        "shared errors cannot be suppressed by owner routing"
    );
    println!(
        "16 background catalog/device/worker/capture observations: 0 root rebuilds; visible MCP and Images receipts + shared error still invalidate"
    );
}

#[test]
fn rune_reactivity_game_link_count_only_invalidates_connection_class() {
    let mut state = State::fixture();
    state.preview = false;
    state.connection = Connection::Connected("fixture".into());
    let mut rt = runtime(state);
    rt.update_if(|s, _| {
        Arc::make_mut(s.settings.as_mut().unwrap())
            .values
            .minigames
            .allow_with_unity = false;
        Arc::make_mut(s.settings.as_mut().unwrap())
            .values
            .game_link
            .enabled = true;
        Windows::attach_fixture(s);
        true
    });
    settle(&mut rt);
    let rev = |rt: &Runtime<State>, kind| rt.state.game_windows.as_ref().unwrap().revision(kind);
    let initial = [rev(&rt, Kind::Chess), rev(&rt, Kind::SeaBattle)];
    let before = rt.stats.rebuilds;
    publish(&mut rt, Update::GameLinkSessions(Some(0)));
    assert_eq!([rev(&rt, Kind::Chess), rev(&rt, Kind::SeaBattle)], initial);
    publish(&mut rt, Update::GameLinkSessions(Some(1)));
    let blocked = [rev(&rt, Kind::Chess), rev(&rt, Kind::SeaBattle)];
    assert!(blocked[0] > initial[0] && blocked[1] > initial[1]);
    for n in 2..6 {
        publish(&mut rt, Update::GameLinkSessions(Some(n)));
    }
    assert_eq!([rev(&rt, Kind::Chess), rev(&rt, Kind::SeaBattle)], blocked);
    assert_eq!(rt.state.games_ui.link_sessions, Some(5));
    assert_eq!(rt.stats.rebuilds, before);
    rt.update_if(|s, _| {
        s.navigate(Page::Sandbox);
        true
    });
    settle(&mut rt);
    let before = rt.stats.rebuilds;
    publish(&mut rt, Update::GameLinkSessions(Some(6)));
    assert_eq!(rt.stats.rebuilds, before);
    publish(&mut rt, Update::GameLinkSessions(Some(0)));
    assert_eq!(
        rt.stats.rebuilds, before,
        "closed inspector is not a game-link consumer"
    );
    assert_eq!(
        [rev(&rt, Kind::Chess), rev(&rt, Kind::SeaBattle)],
        [blocked[0] + 1, blocked[1] + 1]
    );
    rt.update(|s, _| {
        s.sandbox_ui.set_inspector_open(true);
        s.sandbox_ui
            .set_inspector_tab(crate::desktop::sandbox_state::InspectorTab::Session);
    });
    settle(&mut rt);
    let before = rt.stats.rebuilds;
    publish(&mut rt, Update::GameLinkSessions(Some(1)));
    assert!(
        rt.stats.rebuilds > before,
        "mounted Session observes connection class"
    );
    println!(
        "game link: exact count admitted, nonzero count ticks do not republish either game or rebuild Sandbox"
    );
}

fn administration(
    rt: &mut Runtime<State>,
    snapshot: &SettingsSnapshot,
    preset_revision: u64,
    prompt_sets: Vec<neuromita::prompts::PromptSetInfo>,
) {
    use crate::desktop_common::contracts::AdministrationSnapshot;
    use neuromita::presentation::PresetsView;
    publish(
        rt,
        Update::Administration(Box::new(AdministrationSnapshot {
            settings: Arc::new(snapshot.clone()),
            presets: PresetsView {
                assignments: Default::default(),
                revision: preset_revision,
                records: vec![],
                providers: vec![],
                parameters: vec![],
            },
            prompt_sets,
        })),
    );
}

fn saved_edit(
    snapshot: &mut SettingsSnapshot,
    edit: impl FnOnce(&mut neuromita::settings::AppSettings),
) {
    edit(&mut snapshot.values);
    snapshot.revision += 1;
    snapshot.persisted_revision = Some(snapshot.revision);
    snapshot.persistence = neuromita::settings::PersistenceState::Saved(snapshot.revision);
}

#[test]
fn rune_reactivity_administration_is_section_specific() {
    use SettingsArea as A;
    let mut rt = runtime(State::fixture());
    let mut snapshot = (*rt.state.settings.as_ref().unwrap().as_ref()).clone();
    administration(&mut rt, &snapshot, 20, vec![]);
    for (i, section) in [
        A::Language,
        A::Api,
        A::Characters,
        A::Voice,
        A::AiEngine,
        A::Games,
        A::Models,
        A::Images,
        A::Updates,
        A::Datasets,
    ]
    .into_iter()
    .enumerate()
    {
        tab(&mut rt, Tab::Section(section));
        let before = rt.stats.rebuilds;
        saved_edit(&mut snapshot, |v| {
            v.speech.asr.send_delay_ms = 2000 + i as u32 * 100
        });
        administration(&mut rt, &snapshot, 20, vec![]);
        assert_eq!(
            rt.stats.rebuilds, before,
            "foreign ASR edit rebuilt {section:?}"
        );
        assert_eq!(
            rt.state.settings.as_ref().unwrap().revision,
            snapshot.revision
        );
    }
    tab(&mut rt, Tab::Mcp);
    let before = rt.stats.rebuilds;
    saved_edit(&mut snapshot, |v| v.speech.asr.send_delay_ms = 3200);
    administration(&mut rt, &snapshot, 20, vec![]);
    assert_eq!(rt.stats.rebuilds, before);
    tab(&mut rt, Tab::Section(A::Asr));
    assert_eq!(
        rt.state
            .speech
            .number(super::super::features::speech::Number::Delay)
            .text,
        "3.2"
    );
    let before = rt.stats.rebuilds;
    saved_edit(&mut snapshot, |v| v.speech.tts.telegram_wait_seconds = 42);
    administration(&mut rt, &snapshot, 20, vec![]);
    assert_eq!(rt.stats.rebuilds, before);
    saved_edit(&mut snapshot, |v| v.speech.asr.send_delay_ms = 3300);
    administration(&mut rt, &snapshot, 20, vec![]);
    assert!(rt.stats.rebuilds > before);
    assert_eq!(
        rt.state
            .speech
            .number(super::super::features::speech::Number::Delay)
            .text,
        "3.3"
    );
    tab(&mut rt, Tab::Section(A::Voice));
    assert_eq!(
        rt.state
            .telegram()
            .field(super::super::features::telegram::Field::Wait)
            .text,
        "42"
    );
    let before = rt.stats.rebuilds;
    saved_edit(&mut snapshot, |v| v.speech.tts.telegram_wait_seconds = 43);
    administration(&mut rt, &snapshot, 20, vec![]);
    assert!(rt.stats.rebuilds > before);
    println!(
        "12 foreign saved edits across settings sections: zero root rebuilds; relevant ASR/TTS edits still rebuild"
    );
}

#[test]
fn rune_reactivity_administration_preserves_shared_feedback_and_editor_dependencies() {
    use neuromita::settings::{PersistenceState, SettingsError};
    let mut rt = runtime(State::fixture());
    let mut snapshot = (*rt.state.settings.as_ref().unwrap().as_ref()).clone();
    administration(&mut rt, &snapshot, 20, vec![]);
    tab(&mut rt, Tab::Section(SettingsArea::Asr));
    let ticket = uuid::Uuid::new_v4();
    rt.update(|s, _| s.settings_ui.begin(ticket));
    settle(&mut rt);
    let before = rt.stats.rebuilds;
    snapshot.revision += 1;
    snapshot.values.interface.font_size = 18;
    snapshot.persistence = PersistenceState::Pending;
    administration(&mut rt, &snapshot, 20, vec![]);
    assert!(rt.stats.rebuilds > before);
    assert!(rt.state.settings_locked());
    let before = rt.stats.rebuilds;
    snapshot.persisted_revision = Some(snapshot.revision);
    snapshot.persistence = PersistenceState::Saved(snapshot.revision);
    administration(&mut rt, &snapshot, 20, vec![]);
    assert!(rt.stats.rebuilds > before);
    assert!(
        rt.state.settings_locked(),
        "durable observation is not the matching receipt"
    );
    publish(
        &mut rt,
        Update::SettingsReceipt(ticket, Ok(snapshot.revision)),
    );
    assert!(!rt.state.settings_locked());
    let before = rt.stats.rebuilds;
    snapshot.persistence = PersistenceState::Failed {
        revision: snapshot.revision,
        error: SettingsError::Storage("visible persistence error".into()),
    };
    administration(&mut rt, &snapshot, 20, vec![]);
    assert!(rt.stats.rebuilds > before);
    assert!(contains(&rt, "visible persistence error"));
    snapshot.persistence = PersistenceState::Saved(snapshot.revision);
    administration(&mut rt, &snapshot, 20, vec![]);
    let before = rt.stats.rebuilds;
    administration(&mut rt, &snapshot, 21, vec![]);
    assert_eq!(rt.stats.rebuilds, before);
    tab(&mut rt, Tab::Section(SettingsArea::Api));
    let before = rt.stats.rebuilds;
    administration(&mut rt, &snapshot, 22, vec![]);
    assert!(rt.stats.rebuilds > before);
    let set = neuromita::prompts::PromptSetInfo {
        character: neuromita::character::CharacterId::Crazy,
        name: "external set".into(),
        author: "author".into(),
        version: "1".into(),
        description: "test".into(),
    };
    let before = rt.stats.rebuilds;
    administration(&mut rt, &snapshot, 22, vec![set.clone()]);
    assert_eq!(rt.stats.rebuilds, before);
    tab(&mut rt, Tab::Section(SettingsArea::Characters));
    assert!(
        rt.state
            .characters_ui
            .profile()
            .available_sets()
            .any(|s| s.name == "external set")
    );
    let before = rt.stats.rebuilds;
    administration(&mut rt, &snapshot, 22, vec![]);
    assert!(rt.stats.rebuilds > before);
    saved_edit(&mut snapshot, |v| {
        v.interface
            .visibility
            .set_visible(SettingsArea::Characters, false)
    });
    administration(&mut rt, &snapshot, 22, vec![]);
    assert_eq!(rt.state.settings_ui.tab, Tab::General);
    settle(&mut rt);
    let before = rt.stats.rebuilds;
    saved_edit(&mut snapshot, |v| v.speech.asr.send_delay_ms = 3900);
    administration(&mut rt, &snapshot, 22, vec![]);
    assert!(rt.stats.rebuilds > before, "General exposes revision");
}

#[test]
fn rune_reactivity_editor_receipts_are_scoped_and_stale_receipts_are_inert() {
    use neuromita::character::CharacterId;
    let mut rt = runtime(State::fixture());
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::CharacterDebug {
            character: CharacterId::Crazy,
            fields: vec![],
            error: Some("hidden debug error".into()),
        },
    );
    publish(&mut rt, Update::GraphCapability(true));
    publish(
        &mut rt,
        Update::CharacterProfileReceipt(
            uuid::Uuid::new_v4(),
            CharacterId::Kind,
            Err("foreign".into()),
        ),
    );
    publish(&mut rt, Update::PresetEditor(99, Err("stale".into())));
    rt.state
        .api_ui
        .observe(crate::desktop::api_state::fixture());
    let check_ticket = rt.state.api_ui.test_begin_check();
    publish(
        &mut rt,
        Update::PresetChecked(check_ticket + 1, Err("stale".into())),
    );
    assert_eq!(rt.state.api_ui.checking(), Some(check_ticket));
    publish(
        &mut rt,
        Update::PresetChecked(check_ticket, Err("probe rejected".into())),
    );
    assert!(rt.state.api_ui.checking().is_none());
    assert!(
        rt.state
            .api_ui
            .probe_result()
            .is_some_and(|v| v.as_ref().is_err_and(|e| e == "probe rejected"))
    );
    assert_eq!(rt.stats.rebuilds, before);
    assert!(rt.state.characters_ui.graph_reindex);
    assert!(
        rt.state
            .characters_ui
            .debug
            .as_ref()
            .is_some_and(|d| d.2.as_deref() == Some("hidden debug error"))
    );
    tab(&mut rt, Tab::Section(SettingsArea::Characters));
    let before = rt.stats.rebuilds;
    publish(&mut rt, Update::GraphCapability(true));
    publish(
        &mut rt,
        Update::CharacterDebug {
            character: CharacterId::Kind,
            fields: vec![],
            error: Some("foreign".into()),
        },
    );
    publish(
        &mut rt,
        Update::CharacterProfileReceipt(
            uuid::Uuid::new_v4(),
            CharacterId::Crazy,
            Err("no pending operation".into()),
        ),
    );
    assert_eq!(rt.stats.rebuilds, before);
    publish(
        &mut rt,
        Update::CharacterDebug {
            character: CharacterId::Crazy,
            fields: vec![],
            error: Some("updated debug".into()),
        },
    );
    publish(&mut rt, Update::GraphCapability(false));
    assert_eq!(
        rt.stats.rebuilds, before,
        "collapsed debug/absent maintenance must not rebuild"
    );
    assert!(!rt.state.characters_ui.graph_reindex);
    assert_eq!(
        rt.state.characters_ui.debug.as_ref().unwrap().2.as_deref(),
        Some("updated debug")
    );
    rt.update(|s, _| {
        s.settings_ui.expanded.insert("characters-debug", true);
    });
    settle(&mut rt);
    assert!(contains(&rt, "updated debug"));
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::CharacterDebug {
            character: CharacterId::Crazy,
            fields: vec![],
            error: Some("updated debug".into()),
        },
    );
    assert_eq!(rt.stats.rebuilds, before);
    publish(
        &mut rt,
        Update::CharacterDebug {
            character: CharacterId::Crazy,
            fields: vec![],
            error: Some("visible debug".into()),
        },
    );
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert!(contains(&rt, "visible debug"));
    tab(&mut rt, Tab::Section(SettingsArea::Api));
    let before = rt.stats.rebuilds;
    publish(&mut rt, Update::PresetEditor(99, Err("stale".into())));
    publish(&mut rt, Update::PresetChecked(99, Err("stale".into())));
    assert_eq!(rt.stats.rebuilds, before);
    println!(
        "6 hidden receipt observations, 3 stale/duplicate visible character receipts, 2 stale API receipts: zero root rebuilds"
    );
}

#[test]
fn rune_reactivity_hidden_admin_navigation_still_publishes_shared_dispatch_error() {
    let mut rt = runtime(State::fixture());
    let mut snapshot = (*rt.state.settings.as_ref().unwrap().as_ref()).clone();
    administration(&mut rt, &snapshot, 20, vec![]);
    tab(&mut rt, Tab::Section(SettingsArea::Api));
    assert_eq!(
        rt.state.mount().settings(),
        Some(Tab::Section(SettingsArea::Api))
    );
    let mut presets = crate::desktop::api_state::fixture();
    presets.revision = 21;
    rt.state.api_ui.observe(presets);
    rt.state.api_ui.test_begin_check();
    rt.state.runtime = None;
    let before = rt.stats.rebuilds;
    saved_edit(&mut snapshot, |v| {
        v.interface.visibility.set_visible(SettingsArea::Api, false)
    });
    administration(&mut rt, &snapshot, 20, vec![]);
    assert!(rt.state.error.is_some());
    assert!(rt.state.api_ui.checking().is_none());
    assert_eq!(rt.state.settings_ui.tab, Tab::General);
    assert!(rt.stats.rebuilds > before);
}

#[test]
fn rune_reactivity_dataset_owner_fences_dialogs_and_background_receipts() {
    use crate::desktop_common::contracts::dataset::{Action, DatasetView};
    let (mut state, mut rx) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    let mut rt = runtime(state);
    rt.update_if(|s, _| {
        s.refresh_dataset();
        false
    });
    let Command::Dataset(ticket, Action::Refresh, _) = rx.try_recv().unwrap() else {
        panic!("expected query command")
    };
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::DatasetExported(ticket, Err("foreign export".into())),
    );
    assert!(rt.state.dataset_ui.busy());
    assert!(rt.state.dataset_ui.export().is_none());
    publish(
        &mut rt,
        Update::Dataset(
            ticket,
            Ok(Box::new(DatasetView {
                config: None,
                default_directory: "original".into(),
                active: None,
            })),
        ),
    );
    assert!(!rt.state.dataset_ui.busy());
    assert_eq!(rt.state.dataset_ui.draft().directory.text, "original");
    publish(
        &mut rt,
        Update::Dataset(ticket, Err("duplicate query".into())),
    );
    assert!(rt.state.dataset_ui.view().unwrap().is_ok());
    assert_eq!(rt.stats.rebuilds, before);
    rt.update_if(|s, _| {
        s.refresh_dataset();
        false
    });
    let Command::Dataset(next_ticket, Action::Refresh, _) = rx.try_recv().unwrap() else {
        panic!("expected second query")
    };
    assert_ne!(next_ticket, ticket);
    publish(
        &mut rt,
        Update::Dataset(ticket, Err("stale same-kind query".into())),
    );
    assert!(rt.state.dataset_ui.busy());
    assert!(rt.state.dataset_ui.view().unwrap().is_ok());
    publish(
        &mut rt,
        Update::Dataset(
            next_ticket,
            Ok(Box::new(DatasetView {
                config: None,
                default_directory: "original".into(),
                active: None,
            })),
        ),
    );
    assert!(!rt.state.dataset_ui.busy());
    assert_eq!(rt.stats.rebuilds, before);
    tab(&mut rt, Tab::Section(SettingsArea::Datasets));
    // Entering the page refreshes its owner. Complete that actual request.
    if rt.state.dataset_ui.busy() {
        let Command::Dataset(ticket, Action::Refresh, _) = rx.try_recv().unwrap() else {
            panic!("expected query command")
        };
        publish(
            &mut rt,
            Update::Dataset(
                ticket,
                Ok(Box::new(DatasetView {
                    config: None,
                    default_directory: "original".into(),
                    active: None,
                })),
            ),
        );
    }
    rt.update(|s, tx| s.choose_dataset_folder(tx));
    settle(&mut rt);
    assert_eq!(rt.file_dialog().unwrap().0, rune::FileDialogKind::Folder);
    assert!(rt.state.dataset_ui.folder_pending());
    rt.update(|s, _| {
        s.dataset_draft_edit(s.dataset_scope(), false)
            .unwrap()
            .replace_text("new draft")
    });
    rt.resolve_file_dialog(Some("stale path".into())).unwrap();
    settle(&mut rt);
    assert_eq!(rt.state.dataset_ui.draft().directory.text, "new draft");
    assert!(!rt.state.dataset_ui.folder_pending());
    rt.update(|s, tx| s.choose_dataset_folder(tx));
    settle(&mut rt);
    rt.update(|s, _| s.navigate(Page::Home));
    settle(&mut rt);
    assert!(!rt.state.dataset_ui.folder_pending());
    rt.resolve_file_dialog(Some("navigated path".into()))
        .unwrap();
    settle(&mut rt);
    assert_eq!(rt.state.dataset_ui.draft().directory.text, "new draft");
    tab(&mut rt, Tab::Section(SettingsArea::Datasets));
    if rt.state.dataset_ui.busy() {
        let Command::Dataset(ticket, Action::Refresh, _) = rx.try_recv().unwrap() else {
            panic!("expected query command")
        };
        publish(
            &mut rt,
            Update::Dataset(
                ticket,
                Ok(Box::new(DatasetView {
                    config: None,
                    default_directory: "original".into(),
                    active: None,
                })),
            ),
        );
    }
    rt.update(|s, tx| s.choose_dataset_folder(tx));
    settle(&mut rt);
    rt.resolve_file_dialog(Some("current path".into())).unwrap();
    settle(&mut rt);
    assert_eq!(rt.state.dataset_ui.draft().directory.text, "current path");
    assert!(!rt.state.dataset_ui.folder_pending());
}

#[test]
fn rune_dataset_browser_rejects_retired_confirmation_and_file_intents() {
    use crate::desktop::features::dataset::{BrowserChange, BrowserField};
    use crate::desktop_common::contracts::dataset::{Action, ActiveDataset, DatasetView, Query};
    use neuromita::finetune::{
        ExportFormat, ListOutcome, SampleId, SampleSummary, Stats, UtcTimestamp,
    };
    let (mut state, mut rx) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    let mut rt = runtime(state);
    tab(&mut rt, Tab::Section(SettingsArea::Datasets));
    let Command::Dataset(ticket, Action::Refresh, _) = rx.try_recv().unwrap() else {
        panic!("expected refresh")
    };
    let id = SampleId::new();
    publish(
        &mut rt,
        Update::Dataset(
            ticket,
            Ok(Box::new(DatasetView {
                config: None,
                default_directory: "original".into(),
                active: Some(ActiveDataset {
                    query: Query::default(),
                    preview: None,
                    enabled: false,
                    directory: "dataset".into(),
                    stats: Stats {
                        total: 1,
                        ..Default::default()
                    },
                    clear_revision: None,
                    delivery: Default::default(),
                    samples: ListOutcome {
                        rows: vec![SampleSummary {
                            id,
                            timestamp: UtcTimestamp::parse("2026-12-01T00:00:00Z").unwrap(),
                            character_id: "fixture".into(),
                            model: None,
                            rating: None,
                            request_id: None,
                            outcome: None,
                        }],
                        matched: 1,
                        unreadable_lines: 0,
                        unreadable_outcomes: 0,
                    },
                }),
            })),
        ),
    );
    rt.state.open_dataset_browser();
    let retired = rt.state.dataset_scope();
    let first = rt.state.dataset().browser().unwrap().session;
    rt.state.review_dataset_delete(retired, id);
    let old_confirmation = rt.state.dataset_scope();
    rt.state
        .change_dataset_browser(old_confirmation, BrowserChange::DismissDetails);
    rt.state.review_dataset_delete(rt.state.dataset_scope(), id);
    rt.state.confirm_dataset_delete(old_confirmation, id);
    assert!(rx.try_recv().is_err());
    assert_eq!(rt.state.dataset().browser().unwrap().delete, Some(id));
    rt.state
        .change_dataset_browser(rt.state.dataset_scope(), BrowserChange::DismissDetails);
    let lease = rt
        .state
        .begin_dataset_export_dialog(rt.state.dataset_scope())
        .unwrap();
    let field = rt
        .state
        .dataset_browser_edit(rt.state.dataset_scope(), BrowserField::Model)
        .unwrap();
    field.replace_text("other");
    field.replace_text("");
    rt.state
        .finish_dataset_export_dialog(lease, Ok(Some("stale.jsonl".into())));
    assert!(rx.try_recv().is_err());
    let pending = rt
        .state
        .begin_dataset_export_dialog(rt.state.dataset_scope())
        .unwrap();
    rt.state.close_dataset_browser(first);
    rt.state.open_dataset_browser();
    rt.state.close_dataset_browser(first);
    assert!(rt.state.dataset().browser().is_some());
    assert!(
        rt.state
            .dataset_browser_edit(retired, BrowserField::Model)
            .is_none()
    );
    let current = rt
        .state
        .begin_dataset_export_dialog(rt.state.dataset_scope())
        .unwrap();
    rt.state
        .finish_dataset_export_dialog(pending, Ok(Some("retired.jsonl".into())));
    assert!(rt.state.dataset().export_dialog_pending());
    rt.state
        .finish_dataset_export_dialog(current, Ok(Some("current.jsonl".into())));
    let Command::ExportDataset(_, ExportFormat::RawJsonl, path, _, _) = rx.try_recv().unwrap()
    else {
        panic!("expected admitted export")
    };
    assert_eq!(path, std::path::PathBuf::from("current.jsonl"));
    assert!(rx.try_recv().is_err());
    let current_session = rt.state.dataset().browser().unwrap().session;
    rt.state.close_dataset_browser(current_session);
    assert!(rt.state.dataset().busy());
    assert!(rt.state.dataset().browser().is_none());
}

#[test]
fn rune_reactivity_native_update_owner_admits_only_current_phase() {
    use crate::desktop::features::native_update::Operation;
    use neuromita::updater::check::{NativeDownloadResult as D, NativeUpdateResult as U};
    let (mut state, mut rx) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    state.navigate(Page::Logs);
    let mut rt = runtime(state);
    rt.update_if(|s, _| {
        s.check_update();
        false
    });
    let Command::CheckNativeUpdate(check) = rx.try_recv().unwrap() else {
        panic!("expected check command")
    };
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::NativeUpdateDownloaded(check, Err("foreign".into())),
    );
    assert_eq!(rt.state.update_ui.pending(), Some(Operation::Check(check)));
    publish(
        &mut rt,
        Update::NativeUpdateChecked(
            check,
            Ok(U::Available {
                tag: "v9.0.0".into(),
                asset_name: "fixture.zip".into(),
            }),
        ),
    );
    assert!(rt.state.update_ui.can_download());
    publish(
        &mut rt,
        Update::NativeUpdateChecked(check, Err("duplicate".into())),
    );
    assert!(rt.state.update_ui.can_download());
    assert_eq!(rt.stats.rebuilds, before);
    rt.update(|s, _| s.download_update());
    settle(&mut rt);
    assert!(contains(&rt, "Обновление приложения"));
    let downloading = rt.stats.rebuilds;
    let Command::DownloadNativeUpdate(download) = rx.try_recv().unwrap() else {
        panic!("expected download command")
    };
    publish(
        &mut rt,
        Update::NativeUpdateChecked(check, Err("late check".into())),
    );
    assert_eq!(
        rt.state.update_ui.pending(),
        Some(Operation::Download(download))
    );
    assert_eq!(rt.stats.rebuilds, downloading);
    let receipt = D::Verified {
        tag: "v9.0.0".into(),
        asset_name: "fixture.zip".into(),
        size: 1234,
        sha256: "a".repeat(64),
        reused: true,
    };
    publish(
        &mut rt,
        Update::NativeUpdateDownloaded(download, Ok(receipt.clone())),
    );
    assert_eq!(rt.stats.rebuilds, downloading + 1);
    assert!(!contains(&rt, "Обновление приложения"));
    rt.update(|s, _| {
        s.review_update();
        s.prepare_update();
    });
    settle(&mut rt);
    assert!(contains(&rt, "Обновление приложения"));
    let preparing = rt.stats.rebuilds;
    let Command::PrepareNativeUpdate(ticket, actual) = rx.try_recv().unwrap() else {
        panic!("expected prepare command")
    };
    assert_eq!(actual, receipt);
    assert_eq!(
        rt.state.update_ui.pending(),
        Some(Operation::Prepare(ticket))
    );
    publish(
        &mut rt,
        Update::NativeUpdatePrepared(uuid::Uuid::new_v4(), Err("wrong ticket".into())),
    );
    assert_eq!(rt.stats.rebuilds, preparing);
    assert_eq!(
        rt.state.update_ui.pending(),
        Some(Operation::Prepare(ticket))
    );
    publish(
        &mut rt,
        Update::NativeUpdatePrepared(ticket, Err("background prepare failure".into())),
    );
    assert_eq!(rt.state.update_ui.pending(), None);
    assert_eq!(rt.stats.rebuilds, preparing + 1);
    assert!(!contains(&rt, "Обновление приложения"));
    assert_eq!(
        rt.state.update_ui.error(),
        Some("background prepare failure")
    );
    tab(&mut rt, Tab::Section(SettingsArea::Updates));
    assert!(contains(&rt, "background prepare failure"));
    rt.update(|s, _| s.check_update());
    let Command::CheckNativeUpdate(next_check) = rx.try_recv().unwrap() else {
        panic!("expected second check command")
    };
    assert_ne!(check, next_check);
    publish(
        &mut rt,
        Update::NativeUpdateChecked(check, Ok(U::NotPublished)),
    );
    assert_eq!(
        rt.state.update_ui.pending(),
        Some(Operation::Check(next_check))
    );
    publish(&mut rt, Update::Stopped);
    assert_eq!(rt.state.update_ui.pending(), None);
    publish(
        &mut rt,
        Update::NativeUpdateChecked(next_check, Ok(U::NotPublished)),
    );
    assert!(matches!(rt.state.update_ui.checked(), Some(Err(_))));
    rt.update(|s, _| {
        s.connection = Connection::Connected("fixture".into());
        s.check_update();
    });
    let Command::CheckNativeUpdate(retry) = rx.try_recv().unwrap() else {
        panic!("expected retry")
    };
    assert_ne!(retry, next_check);
    publish(
        &mut rt,
        Update::NativeUpdateChecked(next_check, Ok(U::NotPublished)),
    );
    assert_eq!(rt.state.update_ui.pending(), Some(Operation::Check(retry)));
    publish(
        &mut rt,
        Update::NativeUpdateChecked(retry, Err("worker refused".into())),
    );
    assert_eq!(rt.state.update_ui.pending(), None);
    assert!(matches!(rt.state.update_ui.checked(),Some(Err(e)) if e=="worker refused"));
}

#[test]
fn settings_native_tabs_manual_keyboard_skips_hidden_sections() {
    let mut rt = runtime(State::fixture());
    tab(&mut rt, Tab::General);
    rt.update(|s, tx| {
        Arc::make_mut(s.settings.as_mut().unwrap())
            .values
            .interface
            .visibility
            .set_visible(SettingsArea::Language, false);
        tx.focus("settings-tab-general", true);
    });
    settle(&mut rt);
    assert!(rt.find("settings-tab-language").is_none());
    assert_eq!(rt.presented_focus_key(), Some("settings-tab-general"));
    rt.key(rune::KeyEvent {
        key: rune::Key::Right,
        mods: Default::default(),
    });
    settle(&mut rt);
    assert_eq!(rt.presented_focus_key(), Some("settings-tab-runtime"));
    assert_eq!(rt.state.settings_ui.tab, Tab::General);
    rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: Default::default(),
    });
    settle(&mut rt);
    assert_eq!(rt.state.settings_ui.tab, Tab::Section(SettingsArea::Api));
    assert!(rt.accessibility_action("settings-tab-general", rune::rune_a11y::Action::Click, None));
    settle(&mut rt);
    assert_eq!(rt.state.settings_ui.tab, Tab::General);
}

#[test]
fn native_provider_select_skips_disabled_and_scrolls_keyboard_focus() {
    use neuromita::generation::PresetId;
    use rune::{Key, KeyEvent};
    let mut state = State::fixture();
    let mut catalog = super::super::api_state::fixture();
    catalog
        .providers
        .iter_mut()
        .find(|p| p.id == "mistral")
        .unwrap()
        .supported = false;
    state.api_ui.observe(catalog);
    state.api_ui.select(PresetId(3));
    let mut rt = runtime(state);
    tab(&mut rt, Tab::Section(SettingsArea::Api));
    rt.update(|_, tx| tx.focus("api-provider-trigger", true));
    settle(&mut rt);
    let press = |rt: &mut Runtime<State>, key| {
        rt.key(KeyEvent {
            key,
            mods: Default::default(),
        });
        settle(rt);
    };
    let trigger = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("api-provider-trigger"))
        .unwrap();
    assert_eq!(trigger.role, "combobox");
    assert!(trigger.focusable && trigger.label.is_some());
    assert_eq!(rt.presented("api-provider-trigger").unwrap().0[3], 40.0);
    press(&mut rt, Key::Down);
    assert!(rt.state.api_ui.draft.provider_select.is_open());
    assert_eq!(
        rt.presented_focus_key(),
        Some("api-provider-option-compatible")
    );
    assert!(
        !rt.elements()
            .iter()
            .find(|e| e.key.as_deref() == Some("api-provider-option-mistral"))
            .unwrap()
            .focusable
    );
    press(&mut rt, Key::Down);
    assert_eq!(
        rt.presented_focus_key(),
        Some("api-provider-option-openrouter")
    );
    assert_eq!(rt.state.api_ui.draft.template, "compatible");
    press(&mut rt, Key::Escape);
    assert!(!rt.state.api_ui.draft.provider_select.is_open());
    assert_eq!(rt.presented_focus_key(), Some("api-provider-trigger"));
    press(&mut rt, Key::Down);
    press(&mut rt, Key::Text("oll".into()));
    assert_eq!(rt.presented_focus_key(), Some("api-provider-option-ollama"));
    let row = rt.presented("api-provider-option-ollama").unwrap().0;
    let viewport = rt.presented("select-scroll").unwrap().0;
    assert!(
        row[1] >= viewport[1] - 1.0 && row[1] + row[3] <= viewport[1] + viewport[3] + 1.0,
        "focused row {row:?} outside viewport {viewport:?}"
    );
    press(&mut rt, Key::Enter);
    assert_eq!(rt.state.api_ui.draft.template, "ollama");
    assert!(!rt.state.api_ui.draft.provider_select.is_open());
    assert_eq!(rt.presented_focus_key(), Some("api-provider-trigger"));
}

#[test]
fn rune_reactivity_duplicate_mcp_status_is_not_a_visible_change() {
    let mut rt = runtime(State::fixture());
    let status = neuromita::mcp::McpStatus {
        active: true,
        endpoint: "fixture endpoint".into(),
        error: None,
    };
    publish(&mut rt, Update::Mcp(status.clone()));
    tab(&mut rt, Tab::Mcp);
    let before = rt.stats.rebuilds;
    for _ in 0..4 {
        publish(&mut rt, Update::Mcp(status.clone()));
    }
    assert_eq!(rt.stats.rebuilds, before);
    let changed = neuromita::mcp::McpStatus {
        error: Some("fixture MCP fault".into()),
        ..status
    };
    publish(&mut rt, Update::Mcp(changed));
    assert!(rt.stats.rebuilds > before);
    assert_eq!(
        rt.state.mcp_ui.status().unwrap().error.as_deref(),
        Some("fixture MCP fault")
    );
}

#[test]
fn rune_reactivity_numeric_rejection_does_not_clear_other_drafts() {
    use super::super::standard_state::Number;
    use neuromita::presentation::StandardSettingsEdit;
    let (mut state, mut commands) = State::fixture_with_command_channel();
    let snapshot = super::super::settings_state::fixture();
    let old = snapshot.values.interface.font_size.to_string();
    state.observe_standard(&snapshot.values);
    state.settings = Some(snapshot);
    state.connection = Connection::Connected("fixture".into());
    state
        .numeric_ui
        .get_mut(Number::BubbleWidth)
        .unwrap()
        .replace_text("777");
    state
        .numeric_ui
        .get_mut(Number::ChatFont)
        .unwrap()
        .replace_text("31");
    state.reminders_ui.zone.replace_text("Europe/Berlin");
    state.apply(Update::AdminError("unrelated failure".into()));
    assert_eq!(state.numeric_ui.get(Number::ChatFont).unwrap().text, "31");
    assert_eq!(
        state.numeric_ui.get(Number::BubbleWidth).unwrap().text,
        "777"
    );
    assert_eq!(state.reminders_ui.zone.text, "Europe/Berlin");
    state.standard_number(Number::ChatFont, 0);
    let Command::SettingsEdit(
        ticket,
        crate::desktop_common::contracts::SettingsMutation::Standard(
            _,
            StandardSettingsEdit::InterfaceFontSize(31),
        ),
    ) = commands.try_recv().unwrap()
    else {
        panic!("expected numeric edit")
    };
    assert!(state.settings_ui.pending.is_some());
    state.apply(Update::AdminError("foreign failure while saving".into()));
    assert!(state.settings_ui.pending.is_some());
    assert_eq!(state.numeric_ui.get(Number::ChatFont).unwrap().text, "31");
    assert!(!state.apply(Update::SettingsReceipt(
        uuid::Uuid::new_v4(),
        Err("foreign receipt".into())
    )));
    assert!(state.settings_ui.pending.is_some());
    state.apply(Update::SettingsReceipt(ticket, Err("save rejected".into())));
    assert!(state.settings_ui.pending.is_none());
    assert_eq!(state.numeric_ui.get(Number::ChatFont).unwrap().text, old);
    assert_eq!(
        state.numeric_ui.get(Number::BubbleWidth).unwrap().text,
        "777"
    );
    assert_eq!(state.reminders_ui.zone.text, "Europe/Berlin");
    // Closed transport must not leave an optimistic value with no pending command.
    drop(commands);
    state
        .numeric_ui
        .get_mut(Number::ChatFont)
        .unwrap()
        .replace_text("32");
    state.standard_number(Number::ChatFont, 0);
    assert!(state.settings_ui.pending.is_none() && state.error.is_some());
    assert_eq!(state.numeric_ui.get(Number::ChatFont).unwrap().text, old);
    assert_eq!(
        state.numeric_ui.get(Number::BubbleWidth).unwrap().text,
        "777"
    );
    assert_eq!(state.reminders_ui.zone.text, "Europe/Berlin");
}

#[test]
fn rune_reactivity_standard_picker_callbacks_revalidate_current_owners() {
    use super::super::model_catalog::{CatalogObservation, Receipt};
    use crate::desktop_common::contracts::capture::View;
    use neuromita::character::CharacterId;
    use neuromita::{presentation::StandardSettingsEdit, settings::InstalledWorkerReference};
    let (mut state, mut commands) = State::fixture_with_command_channel();
    let settings = super::super::settings_state::fixture();
    state.observe_standard(&settings.values);
    state.settings = Some(settings);
    state.connection = Connection::Connected("fixture".into());
    state.hub = super::super::hub_fixture::fixture();
    state
        .hub
        .fixture_catalog_mut()
        .fixture_observation(CatalogObservation::Ready);
    let reference = InstalledWorkerReference {
        model_id: "embedding".into(),
        package_id: "semantic".into(),
    };
    let receipt = Receipt {
        reference: reference.clone(),
        service: AiService::Embedding,
        selectable: true,
        selected: false,
        ready: true,
        rvc_available: false,
        rvc_required: false,
        rvc_enabled: false,
    };
    state.navigate(Page::Settings);
    state.select_settings_tab(Tab::Section(SettingsArea::Models));
    let epoch = state.standard_stamp(super::super::standard_state::StandardSurface::Rag);
    // The option was removed or is no longer selectable in the current inventory.
    state.choose_knowledge_model(epoch, AiService::Embedding, &reference);
    assert!(commands.try_recv().is_err());
    state.hub.fixture_catalog_mut().fixture_packages_mut()[0].models[0]
        .receipts
        .push(receipt.clone());
    state.navigate(Page::Home);
    state.navigate(Page::Settings);
    state.choose_knowledge_model(epoch, AiService::Embedding, &reference);
    assert!(commands.try_recv().is_err());
    let epoch = state.standard_stamp(super::super::standard_state::StandardSurface::Rag);
    state.choose_knowledge_model(epoch, AiService::Reranker, &reference);
    assert!(commands.try_recv().is_err());
    state.hub.fixture_catalog_mut().fixture_packages_mut()[0].models[0]
        .receipts
        .last_mut()
        .unwrap()
        .selectable = false;
    state.choose_knowledge_model(epoch, AiService::Embedding, &reference);
    assert!(commands.try_recv().is_err());
    state.hub.fixture_catalog_mut().fixture_packages_mut()[0].models[0]
        .receipts
        .last_mut()
        .unwrap()
        .selectable = true;
    state.choose_knowledge_model(epoch, AiService::Embedding, &reference);
    assert!(
        matches!(commands.try_recv().unwrap(),Command::HubWorkerAt(_, HubWorkerAction::SelectKnowledge(AiService::Embedding,r)) if r==reference)
    );
    state.hub.fixture_clear_pending();
    state.select_settings_tab(Tab::Section(SettingsArea::Images));
    state.selection = Some(ChatSelection {
        character: CharacterId::Crazy,
        revision: 1,
    });
    state.chat.fixture_observe_selection();
    let inventory = uuid::Uuid::new_v4();
    state.observe_capture(View {
        available: true,
        cameras: vec!["Camera".into()],
        camera_ids: vec!["stable-id".into()],
        camera_inventory: inventory,
        busy: false,
        frames: Arc::from([]),
        preview_id: None,
        preview_origin: None,
        status: String::new(),
    });
    assert!(state.camera_controls_ready());
    let epoch = state.navigation_epoch();
    state.choose_camera(epoch, uuid::Uuid::new_v4(), None);
    state.choose_camera(epoch, uuid::Uuid::new_v4(), Some(0));
    state.choose_camera(epoch, inventory, Some(1));
    state.chat.selection_changed();
    state.choose_camera(epoch, inventory, Some(0));
    state.chat.fixture_observe_selection();
    state.select_settings_tab(Tab::General);
    state.select_settings_tab(Tab::Section(SettingsArea::Images));
    state.choose_camera(epoch, inventory, Some(0));
    assert!(commands.try_recv().is_err());
    state.choose_camera(state.navigation_epoch(), inventory, Some(0));
    assert!(
        matches!(commands.try_recv().unwrap(),Command::SettingsEdit(_,crate::desktop_common::contracts::SettingsMutation::Standard(_,StandardSettingsEdit::Capture(c))) if c.camera.device_id.as_deref()==Some("stable-id"))
    );
}

#[test]
fn rune_reactivity_release_feed_observes_only_visible_records_and_current_actions() {
    use neuromita::{presentation::ReleaseLoadState, releases::ReleaseRecord};
    let mut records: Vec<_> = (0..5)
        .map(|i| ReleaseRecord {
            id: format!("feed-{i}"),
            title: format!("Release {i}"),
            date: "2026-12-10".into(),
            summary: format!("summary {i}"),
            details: format!("details {i}"),
            url: format!("https://example.invalid/{i}"),
            prerelease: false,
        })
        .collect();
    let snapshot = |records: &[ReleaseRecord], state| {
        Arc::new(ReleasesSnapshot {
            closed: false,
            state,
            records: Arc::from(records.to_vec()),
        })
    };
    let mut s = State::fixture();
    s.release_ui
        .observe(snapshot(&records, ReleaseLoadState::Ready));
    let mut rt = runtime(s);
    let baseline = rt.stats.rebuilds;
    records[4].title = "hidden record edited".into();
    publish(
        &mut rt,
        Update::Releases(snapshot(&records, ReleaseLoadState::Ready)),
    );
    assert_eq!(rt.stats.rebuilds, baseline);
    records[0].details = "details not displayed on Home".into();
    records[0].url = "https://example.invalid/updated-url".into();
    publish(
        &mut rt,
        Update::Releases(snapshot(&records, ReleaseLoadState::Loading)),
    );
    assert_eq!(rt.stats.rebuilds, baseline);
    let old_binding = rt
        .state
        .release_read(crate::desktop::features::releases::Surface::Home)
        .unwrap()
        .binding;
    rt.update(|_, tx| tx.focus("home-release-feed-0", true));
    settle(&mut rt);
    assert_eq!(rt.presented_focus_key(), Some("home-release-feed-0"));
    rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: Default::default(),
    });
    settle(&mut rt);
    assert_eq!(
        rt.take_url_requests(),
        vec!["https://example.invalid/updated-url"]
    );
    let baseline = rt.stats.rebuilds;
    records[0].title = "visible record edited".into();
    publish(
        &mut rt,
        Update::Releases(snapshot(&records, ReleaseLoadState::Ready)),
    );
    assert!(rt.stats.rebuilds > baseline);
    assert!(contains(&rt, "visible record edited"));
    rt.update(|s, _| s.navigate(Page::Releases));
    settle(&mut rt);
    rt.update(|s, tx| {
        s.release_intent(
            s.release_read(crate::desktop::features::releases::Surface::Full)
                .unwrap()
                .binding,
            crate::desktop::release_state::ReleaseIntent::Toggle("feed-4"),
            tx,
        )
    });
    settle(&mut rt);
    assert_eq!(rt.state.release_ui.expanded(), Some("feed-4"));
    assert!(contains(&rt, "details 4"));
    rt.update(|s, _| s.navigate(Page::About));
    settle(&mut rt);
    let baseline = rt.stats.rebuilds;
    records.truncate(3);
    publish(
        &mut rt,
        Update::Releases(snapshot(&records, ReleaseLoadState::Ready)),
    );
    assert_eq!(rt.state.release_ui.expanded(), None);
    assert_eq!(rt.stats.rebuilds, baseline);
    rt.update(|s, _| s.navigate(Page::Home));
    settle(&mut rt);
    rt.update(|s, tx| {
        s.release_intent(
            old_binding,
            crate::desktop::release_state::ReleaseIntent::Open("feed-0"),
            tx,
        )
    });
    settle(&mut rt);
    assert!(rt.take_url_requests().is_empty());
    rt.update(|s, tx| {
        s.release_intent(
            s.release_read(crate::desktop::features::releases::Surface::Home)
                .unwrap()
                .binding,
            crate::desktop::release_state::ReleaseIntent::Open("feed-4"),
            tx,
        )
    });
    settle(&mut rt);
    assert!(rt.take_url_requests().is_empty());
    println!(
        "hidden release changes and feed shrink: zero root rebuilds; current URL and stale navigation/removed ID fences verified"
    );
}

#[test]
fn rune_python_presets_folder_only_requests_a_preview_and_rejects_stale_navigation() {
    use crate::desktop_common::contracts::ProfileAction;
    use rune::rune_a11y::Action;
    let (mut state, mut rx) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    let mut rt = runtime(state);
    tab(&mut rt, Tab::General);
    rt.update(|s, _| s.set_settings_section_open("profile-transfer", true));
    settle(&mut rt);
    let path = std::env::temp_dir().join("unopened-python-folder");
    assert!(rt.accessibility_action("profile-python-presets", Action::Click, None));
    settle(&mut rt);
    assert!(rt.file_dialog().is_none());
    assert!(rt.accessibility_action("profile-python-import", Action::Click, None));
    settle(&mut rt);
    assert_eq!(rt.file_dialog().unwrap().0, rune::FileDialogKind::Folder);
    rt.update(|s, _| s.navigate(Page::Home));
    settle(&mut rt);
    rt.resolve_file_dialog(Some(path.clone())).unwrap();
    settle(&mut rt);
    assert!(rx.try_recv().is_err());
    tab(&mut rt, Tab::General);
    rt.update(|s, _| s.set_settings_section_open("profile-transfer", true));
    settle(&mut rt);
    // Returning after a stale dialog preserves the selected group.
    assert!(rt.file_dialog().is_none());
    assert!(rt.accessibility_action("profile-python-import", Action::Click, None));
    settle(&mut rt);
    rt.resolve_file_dialog(Some(path.clone())).unwrap();
    settle(&mut rt);
    assert!(
        matches!(rx.try_recv(), Ok(Command::Profile(_, ProfileAction::CatalogFolder(p))) if p == path)
    );
    assert!(rx.try_recv().is_err());
}

#[test]
fn rune_python_voice_review_waits_for_selection_and_dispatches_only_selected_fields() {
    use crate::desktop_common::contracts::{ProfileAction, ProfileResult};
    use neuromita::settings::PythonFolderReview;
    use rune::rune_a11y::Action;
    let (mut state, mut rx) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    let mut rt = runtime(state);
    tab(&mut rt, Tab::General);
    rt.update(|s, _| s.set_settings_section_open("profile-transfer", true));
    settle(&mut rt);
    assert!(rt.accessibility_action("profile-python-voice", Action::Click, None));
    settle(&mut rt);
    assert!(rt.file_dialog().is_none());
    assert!(rt.accessibility_action("profile-python-import", Action::Click, None));
    settle(&mut rt);
    let root = std::env::temp_dir().join(format!("rune-voice-{}", uuid::Uuid::new_v4()));
    let folder = root.join("Settings");
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("voice_model_settings.json");
    std::fs::write(
        &file,
        br#"{"high":{"seed":91,"nfe_step":"21","secret":"private-marker"}}"#,
    )
    .unwrap();
    rt.resolve_file_dialog(Some(root.clone())).unwrap();
    settle(&mut rt);
    let Command::Profile(ticket, ProfileAction::PythonVoiceFolder(path)) = rx.try_recv().unwrap()
    else {
        panic!("expected preview request")
    };
    let review =
        PythonFolderReview::inspect_voice(path, rt.state.settings.as_deref().unwrap()).unwrap();
    assert!(!review.changed());
    publish(
        &mut rt,
        Update::Profile(ticket, Ok(ProfileResult::PythonReview(Box::new(review)))),
    );
    settle(&mut rt);
    assert!(contains(&rt, "high.nfe_step = 21"));
    assert!(!contains(&rt, "private-marker"));
    assert!(rx.try_recv().is_err());
    assert!(rt.accessibility_action("python-field-0", Action::Click, None));
    settle(&mut rt);
    assert!(rt.accessibility_action("profile-python-confirm", Action::Click, None));
    settle(&mut rt);
    let Command::Profile(_, ProfileAction::PythonApply(review)) = rx.try_recv().unwrap() else {
        panic!("expected reviewed voice settings")
    };
    assert!(review.is_voice() && review.selected(0) && !review.selected(1));
    std::fs::remove_file(file).unwrap();
    std::fs::remove_dir(folder).unwrap();
    std::fs::remove_dir(root).unwrap();
}

#[test]
fn rune_provider_review_reuses_folder_without_dispatching_connect() {
    use crate::desktop_common::contracts::ProfileAction;
    use rune::rune_a11y::Action;
    let (mut state, mut rx) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    let mut rt = runtime(state);
    tab(&mut rt, Tab::General);
    rt.update(|s, _| s.set_settings_section_open("profile-transfer", true));
    settle(&mut rt);
    let path = std::env::temp_dir().join("unopened-provider-fixture");
    assert!(rt.accessibility_action("profile-python-fish", Action::Click, None));
    settle(&mut rt);
    assert!(rt.accessibility_action("profile-python-telegram", Action::Click, None));
    settle(&mut rt);
    assert!(rt.file_dialog().is_none());
    assert!(rt.accessibility_action("profile-python-import", Action::Click, None));
    settle(&mut rt);
    rt.resolve_file_dialog(Some(path.clone())).unwrap();
    settle(&mut rt);
    let Command::Profile(ticket, ProfileAction::FishFolder(selected)) = rx.try_recv().unwrap()
    else {
        panic!("expected Fish preview");
    };
    assert_eq!(selected, path);
    publish(&mut rt, Update::Profile(ticket, Err("fixture".into())));
    settle(&mut rt);
    assert!(rt.accessibility_action("profile-python-next", Action::Click, None));
    settle(&mut rt);
    assert!(rt.file_dialog().is_none());
    assert!(
        matches!(rx.try_recv(), Ok(Command::Profile(_, ProfileAction::TelegramFolder(selected))) if selected == path)
    );
    assert!(rx.try_recv().is_err());
}

#[test]
fn rune_python_folder_previews_visible_fields_and_dispatches_only_selection() {
    use crate::desktop_common::contracts::{ProfileAction, ProfileResult};
    use neuromita::settings::PythonFolderReview;
    use rune::rune_a11y::Action;
    let (mut state, mut rx) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    let mut rt = runtime(state);
    tab(&mut rt, Tab::General);
    rt.update(|s, _| s.set_settings_section_open("profile-transfer", true));
    settle(&mut rt);
    assert!(rt.accessibility_action("profile-python", Action::Click, None));
    settle(&mut rt);
    assert!(rt.file_dialog().is_none());
    assert!(rt.accessibility_action("profile-python-import", Action::Click, None));
    settle(&mut rt);
    assert_eq!(rt.file_dialog().unwrap().0, rune::FileDialogKind::Folder);
    let root = std::env::temp_dir().join(format!("rune-profile-{}", uuid::Uuid::new_v4()));
    let folder = root.join("Settings");
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("settings.json");
    std::fs::write(&file, br#"{"CHAT_FONT_SIZE":33,"SILERO_TIME":"27","API_KEY":"secret-marker","RAG_MAX_RESULTS":76,"VOICEOVER_LOCAL_CHAT":true,"USE_VOICEOVER":false,"RAG_FAKE_PRIVATE_MARKER":true}"#).unwrap();
    rt.resolve_file_dialog(Some(root.clone())).unwrap();
    settle(&mut rt);
    let Command::Profile(ticket, ProfileAction::PythonFolder(path)) = rx.try_recv().unwrap() else {
        panic!("expected preview request")
    };
    assert_eq!(path, root);
    let review = PythonFolderReview::inspect(path, rt.state.settings.as_deref().unwrap()).unwrap();
    publish(
        &mut rt,
        Update::Profile(ticket, Ok(ProfileResult::PythonReview(Box::new(review)))),
    );
    settle(&mut rt);
    assert!(contains(&rt, "CHAT_FONT_SIZE = 33"));
    assert!(contains(&rt, "SILERO_TIME = 27"));
    assert!(contains(&rt, "VOICEOVER_LOCAL_CHAT = false"));
    assert!(contains(&rt, "RAG_MAX_RESULTS"));
    assert!(!contains(&rt, "RAG_FAKE_PRIVATE_MARKER"));
    assert!(!contains(&rt, "secret-marker"));
    assert!(rt.accessibility_action("python-field-0", Action::Click, None));
    settle(&mut rt);
    assert!(rt.accessibility_action("profile-python-confirm", Action::Click, None));
    settle(&mut rt);
    let Command::Profile(_, ProfileAction::PythonApply(review)) = rx.try_recv().unwrap() else {
        panic!("expected reviewed preferences")
    };
    assert!(!review.selected(0));
    assert!(review.selected(1));
    std::fs::remove_file(file).unwrap();
    std::fs::remove_dir(folder).unwrap();
    std::fs::remove_dir(root).unwrap();
}

#[test]
fn rune_reactivity_beat_folder_rejects_stale_native_dialog() {
    use neuromita::presentation::StandardSettingsEdit;
    let (mut s, mut rx) = State::fixture_with_command_channel();
    s.connection = Connection::Connected("fixture".into());
    let mut rt = runtime(s);
    tab(&mut rt, Tab::Section(SettingsArea::Games));
    rt.update(|s, _| s.set_settings_section_open("game-beat", true));
    assert!(matches!(rx.try_recv().unwrap(), Command::BeatCache(..)));
    let expected = rt.state.settings.as_ref().unwrap().values.beats.clone();
    let epoch = rt.state.beat_folder_scope();
    rt.update(|s, tx| s.choose_beat_folder(epoch, expected.clone(), tx));
    settle(&mut rt);
    assert_eq!(rt.file_dialog().unwrap().0, rune::FileDialogKind::Folder);
    rt.update(|s, _| s.navigate(Page::Home));
    settle(&mut rt);
    let before = rt.stats.rebuilds;
    rt.resolve_file_dialog(Some(std::path::PathBuf::from("unused-stale-folder")))
        .unwrap();
    settle(&mut rt);
    assert!(rx.try_recv().is_err());
    let stale_rebuilds = rt.stats.rebuilds - before;
    rt.update(|_, tx| {
        tx.open_folder(
            rune::FileDialogOptions::default(),
            |_: &mut State, _, tx| tx.live_only(),
        )
    });
    settle(&mut rt);
    let before = rt.stats.rebuilds;
    rt.resolve_file_dialog(Some("ignored-control".into()))
        .unwrap();
    settle(&mut rt);
    let control_rebuilds = rt.stats.rebuilds - before;
    assert_eq!(stale_rebuilds, control_rebuilds);
    println!(
        "stale native folder receipt: {stale_rebuilds} rebuilds; empty native callback control: {control_rebuilds}"
    );
    rt.update(|s, _| s.navigate(Page::Settings));
    settle(&mut rt);
    let epoch = rt.state.beat_folder_scope();
    rt.update(|s, tx| s.choose_beat_folder(epoch, expected.clone(), tx));
    settle(&mut rt);
    let current = std::env::temp_dir().join("rune-beat-selected");
    rt.resolve_file_dialog(Some(current.clone())).unwrap();
    settle(&mut rt);
    assert!(
        matches!(rx.try_recv().unwrap(),Command::SettingsEdit(_,crate::desktop_common::contracts::SettingsMutation::Standard(_,StandardSettingsEdit::Beats(v))) if v.media_root==Some(current))
    );
    println!(
        "stale native folder receipt: zero commands; current receipt issued exact settings command"
    );
}

#[test]
fn rune_reactivity_hub_dialogs_revalidate_current_owner_and_draft() {
    use crate::desktop::hub_state::{Category, DetailTab};
    let (mut s, mut rx) = State::fixture_with_command_channel();
    s.connection = Connection::Connected("fixture".into());
    s.hub = crate::desktop::hub_fixture::fixture();
    s.page = Page::AiHub;
    s.hub.set_category(Category::Voices);
    let mut rt = runtime(s);
    rt.update(|s, tx| s.choose_hub_voice_import(s.navigation_epoch(), s.hub.detail_scope(), tx));
    settle(&mut rt);
    assert_eq!(rt.file_dialog().unwrap().0, rune::FileDialogKind::Open);
    rt.update(|s, _| s.hub.set_category(Category::Tts));
    settle(&mut rt);
    rt.resolve_file_dialog(Some("ignored-voice".into()))
        .unwrap();
    settle(&mut rt);
    assert!(rx.try_recv().is_err());
    rt.update(|s, _| {
        let package = s
            .hub
            .fixture_catalog_mut()
            .fixture_packages_mut()
            .iter_mut()
            .find(|p| p.key.package_id == "f5-tts")
            .unwrap();
        package.verified = true;
        for model in &mut package.models {
            model.artifacts = vec![("weights".into(), true)];
        }
        let key = package.key.clone();
        s.hub.select_package(key);
        s.hub.set_detail_tab(DetailTab::Resources);
    });
    settle(&mut rt);
    rt.update(|s, tx| {
        s.choose_hub_artifact(
            s.navigation_epoch(),
            s.hub.detail_scope(),
            "weights".into(),
            None,
            tx,
        )
    });
    settle(&mut rt);
    assert_eq!(rt.file_dialog().unwrap().0, rune::FileDialogKind::Open);
    rt.update(|s, _| {
        let key = s.hub.browser().selected().cloned().unwrap();
        let model = s.hub.browser().model_id().unwrap().to_owned();
        s.hub
            .change_artifact(&key, &model, "weights".into(), Some("newer-draft".into()));
    });
    settle(&mut rt);
    rt.resolve_file_dialog(Some("older-dialog".into())).unwrap();
    settle(&mut rt);
    assert_eq!(
        rt.state.hub.browser().paths().get("weights").unwrap(),
        std::path::Path::new("newer-draft")
    );
    rt.update(|s, tx| {
        s.choose_hub_artifact(
            s.navigation_epoch(),
            s.hub.detail_scope(),
            "weights".into(),
            s.hub.browser().paths().get("weights").cloned(),
            tx,
        )
    });
    settle(&mut rt);
    rt.resolve_file_dialog(Some("current-weights".into()))
        .unwrap();
    settle(&mut rt);
    assert_eq!(
        rt.state.hub.browser().paths().get("weights").unwrap(),
        std::path::Path::new("current-weights")
    );
    rt.update(|s, tx| {
        s.remove_hub_artifact(
            s.navigation_epoch(),
            &s.hub.detail_scope(),
            "weights",
            Some(&"newer-draft".into()),
            tx,
        )
    });
    settle(&mut rt);
    assert_eq!(
        rt.state.hub.browser().paths().get("weights").unwrap(),
        std::path::Path::new("current-weights")
    );
    rt.update(|s, tx| {
        s.remove_hub_artifact(
            s.navigation_epoch(),
            &s.hub.detail_scope(),
            "weights",
            s.hub.browser().paths().get("weights").cloned().as_ref(),
            tx,
        )
    });
    settle(&mut rt);
    assert!(!rt.state.hub.browser().paths().contains_key("weights"));
    rt.update(|s, _| {
        s.hub.clear_selection();
        s.hub.set_category(Category::Voices);
    });
    settle(&mut rt);
    rt.update(|s, tx| s.choose_hub_voice_import(s.navigation_epoch(), s.hub.detail_scope(), tx));
    settle(&mut rt);
    rt.resolve_file_dialog(Some("current-voice".into()))
        .unwrap();
    settle(&mut rt);
    assert!(
        matches!(rx.try_recv().unwrap(),Command::VoiceSetAt(_, VoiceSetAction::Import(p)) if p==std::path::Path::new("current-voice"))
    );
}

#[test]
fn rune_reactivity_sandbox_file_dialog_rejects_reentry_and_existing_attachment() {
    let (mut s, mut rx) = State::fixture_with_command_channel();
    s.connection = Connection::Connected("fixture".into());
    s.selection = Some(ChatSelection {
        character: neuromita::character::CharacterId::Crazy,
        revision: 1,
    });
    s.navigate(Page::Sandbox);
    let mut rt = runtime(s);
    let open = |rt: &mut Runtime<State>| {
        rt.update(|s, tx| s.choose_sandbox_file("Choose".into(), tx));
        settle(rt);
        assert_eq!(rt.file_dialog().unwrap().0, rune::FileDialogKind::Open);
        assert!(!rt.state.can_attach());
    };
    open(&mut rt);
    rt.update(|s, _| {
        s.navigate(Page::Home);
        s.navigate(Page::Sandbox);
    });
    settle(&mut rt);
    rt.resolve_file_dialog(Some("stale.txt".into())).unwrap();
    settle(&mut rt);
    assert!(rt.state.sandbox_ui.file.is_none());
    open(&mut rt);
    rt.update(|s, _| s.stage_file(s.origin().unwrap(), "newer.txt".into()));
    settle(&mut rt);
    rt.resolve_file_dialog(Some("older.txt".into())).unwrap();
    settle(&mut rt);
    assert_eq!(rt.state.sandbox_ui.file.as_ref().unwrap().path, "newer.txt");
    rt.update(|s, _| s.sandbox_ui.file = None);
    settle(&mut rt);
    open(&mut rt);
    rt.resolve_file_dialog(Some("current.txt".into())).unwrap();
    settle(&mut rt);
    assert_eq!(
        rt.state.sandbox_ui.file.as_ref().unwrap().path,
        "current.txt"
    );
    assert!(rx.try_recv().is_err());
}

#[test]
fn rune_reactivity_cloud_watch_cannot_settle_or_retarget_commands() {
    use crate::desktop_common::contracts::{Command, RemoteVoiceAction};
    use neuromita::{
        remote_voice::{RemoteVoiceConfig, RemoteVoiceConfiguration},
        settings::TtsBackend,
    };
    let (mut state, mut commands) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    let mut rt = runtime(state);
    rt.update_if(|s, _| {
        Arc::make_mut(s.settings.as_mut().unwrap())
            .values
            .speech
            .tts
            .backend = TtsBackend::Api;
        true
    });
    tab(&mut rt, Tab::Section(SettingsArea::Voice));
    let mut config = RemoteVoiceConfig::default();
    let observed = |revision, config: RemoteVoiceConfig| {
        Update::RemoteVoiceObserved(RemoteVoiceConfiguration {
            revision,
            config,
            phase: "saved".into(),
            busy: false,
        })
    };
    publish(&mut rt, observed(3, config.clone()));
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::TelegramAuth {
            runtime: neuromita::telegram_admin::TelegramRuntime::Ready,
            phase: 3,
            status: "hidden telegram".into(),
        },
    );
    assert_eq!(rt.stats.rebuilds, before);
    assert_eq!(rt.state.telegram().phase(), 3);
    let scope = rt.state.cloud_scope();
    assert!(scope.is_some());
    rt.update_if(|s, _| {
        s.remote_action(scope, crate::desktop::features::cloud_voice::Intent::Add);
        true
    });
    let ticket = rt.state.cloud_voice_ui.pending_ticket().unwrap();
    assert!(
        std::iter::from_fn(|| commands.try_recv().ok()).any(
            |c| matches!(c,Command::RemoteVoiceRequest(t,3,RemoteVoiceAction::Add) if t==ticket)
        )
    );
    config.add().unwrap();
    publish(&mut rt, observed(4, config.clone()));
    assert_eq!(rt.state.cloud_voice_ui.pending_ticket(), Some(ticket));
    let before = rt.stats.rebuilds;
    publish(&mut rt, observed(4, config.clone()));
    publish(&mut rt, observed(3, RemoteVoiceConfig::default()));
    publish(
        &mut rt,
        Update::RemoteVoiceReceipt(uuid::Uuid::new_v4(), Ok(())),
    );
    assert_eq!(rt.stats.rebuilds, before);
    assert_eq!(rt.state.cloud_voice_ui.pending_ticket(), Some(ticket));
    publish(
        &mut rt,
        Update::RemoteVoiceReceipt(ticket, Err("fixture command rejection".into())),
    );
    assert!(!rt.state.cloud_voice_ui.pending());
    assert_eq!(
        rt.state.cloud_voice_ui.status(),
        "fixture command rejection"
    );
    let before = rt.stats.rebuilds;
    publish(&mut rt, observed(4, config.clone()));
    assert_eq!(rt.stats.rebuilds, before);
    assert_eq!(
        rt.state.cloud_voice_ui.status(),
        "fixture command rejection"
    );
    rt.update_if(|s, _| {
        s.remote_action(scope, crate::desktop::features::cloud_voice::Intent::Delete);
        false
    });
    assert!(!rt.state.cloud_voice_ui.pending());
    assert!(
        !std::iter::from_fn(|| commands.try_recv().ok())
            .any(|c| matches!(c, Command::RemoteVoiceRequest(..)))
    );
    let scope = rt.state.cloud_scope();
    rt.update_if(|s, _| {
        s.remote_action(scope, crate::desktop::features::cloud_voice::Intent::Delete);
        true
    });
    let next = rt.state.cloud_voice_ui.pending_ticket().unwrap();
    assert_ne!(ticket, next);
    assert!(std::iter::from_fn(|| commands.try_recv().ok()).any(
        |c| matches!(c,Command::RemoteVoiceRequest(t,4,RemoteVoiceAction::Delete) if t==next)
    ));
    rt.update_if(|s, _| {
        s.navigate(Page::Home);
        true
    });
    settle(&mut rt);
    let before = rt.stats.rebuilds;
    publish(&mut rt, Update::RemoteVoiceReceipt(ticket, Ok(())));
    assert_eq!(rt.state.cloud_voice_ui.pending_ticket(), Some(next));
    publish(&mut rt, Update::RemoteVoiceReceipt(next, Ok(())));
    assert_eq!(rt.stats.rebuilds, before);
    assert!(!rt.state.cloud_voice_ui.pending());
    rt.update_if(|s, _| {
        s.cloud_voice_ui.interrupted("fixture shutdown");
        true
    });
    assert_eq!(rt.state.cloud_voice_ui.revision(), None);
    println!(
        "cloud: coherent watch, duplicate/stale observations, wrong/previous ticket, hidden receipt and stale scope all fenced"
    );
}

#[test]
fn rune_reactivity_settings_receipt_before_authoritative_observation() {
    use super::super::standard_state::Number;
    use neuromita::presentation::StandardSettingsEdit;
    let (mut state, mut commands) = State::fixture_with_command_channel();
    let mut snapshot = (*super::super::settings_state::fixture()).clone();
    state.connection = Connection::Connected("fixture".into());
    state.observe_standard(&snapshot.values);
    let old = snapshot.values.interface.font_size.to_string();
    let mut rt = runtime(state);
    administration(&mut rt, &snapshot, 20, vec![]);
    tab(&mut rt, Tab::General);
    rt.update(|s, _| {
        s.numeric_ui
            .get_mut(Number::BubbleWidth)
            .unwrap()
            .replace_text("777");
        s.numeric_ui
            .get_mut(Number::ChatFont)
            .unwrap()
            .replace_text("31");
        s.standard_number(Number::ChatFont, 0);
    });
    let Command::SettingsEdit(
        ticket,
        crate::desktop_common::contracts::SettingsMutation::Standard(
            _,
            StandardSettingsEdit::InterfaceFontSize(31),
        ),
    ) = commands.try_recv().unwrap()
    else {
        panic!("expected numeric edit")
    };
    let accepted = snapshot.revision + 2;
    publish(&mut rt, Update::SettingsReceipt(ticket, Ok(accepted)));
    assert!(rt.state.settings_ui.pending.is_some());
    publish(
        &mut rt,
        Update::SettingsReceipt(ticket, Err("duplicate".into())),
    );
    assert!(rt.state.settings_ui.pending.is_some());
    saved_edit(&mut snapshot, |_| {});
    administration(&mut rt, &snapshot, 20, vec![]);
    assert!(rt.state.settings_ui.pending.is_some());
    assert_eq!(
        rt.state.numeric_ui.get(Number::ChatFont).unwrap().text,
        "31"
    );
    saved_edit(&mut snapshot, |_| {});
    administration(&mut rt, &snapshot, 20, vec![]);
    assert!(rt.state.settings_ui.pending.is_none());
    assert_eq!(rt.state.numeric_ui.get(Number::ChatFont).unwrap().text, old);
    assert_eq!(
        rt.state.numeric_ui.get(Number::BubbleWidth).unwrap().text,
        "777"
    );
}

#[test]
fn rune_reactivity_rvc_receipt_is_not_an_administration_ack() {
    use super::super::{hub_state::Pending, model_catalog::Receipt};
    use neuromita::settings::InstalledWorkerReference;
    let (mut state, mut commands) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    let reference = InstalledWorkerReference {
        model_id: "rvc".into(),
        package_id: "voice".into(),
    };
    let receipt = Receipt {
        reference: reference.clone(),
        service: AiService::VoiceConversion,
        selectable: true,
        selected: false,
        ready: true,
        rvc_available: true,
        rvc_required: false,
        rvc_enabled: true,
    };
    state.hub_select(receipt.clone());
    let Command::Native(NativeCommand::SelectRvcModelAt(first, selected)) =
        commands.try_recv().unwrap()
    else {
        panic!("expected RVC command")
    };
    assert_eq!(selected, reference);
    state.apply(Update::AdminSaved);
    state.apply(Update::AdminError("unrelated error".into()));
    state.apply(Update::WorkerBrowserAt(
        uuid::Uuid::new_v4(),
        Ok(WorkerBrowserUpdate::UpdatesChecked),
    ));
    assert_eq!(state.hub.pending_kind(), Some(Pending::RvcSelection));
    assert_eq!(state.hub.pending_ticket(), Some(first));
    assert!(!state.apply(Update::RvcSelected(uuid::Uuid::new_v4(), Ok(()))));
    assert!(state.apply(Update::RvcSelected(first, Ok(()))));
    assert!(state.hub.pending_kind().is_none());
    state.hub_select(receipt);
    let Command::Native(NativeCommand::SelectRvcModelAt(second, _)) = commands.try_recv().unwrap()
    else {
        panic!("expected second RVC command")
    };
    assert_ne!(first, second);
    assert!(!state.apply(Update::RvcSelected(first, Err("old failure".into()))));
    assert_eq!(state.hub.pending_kind(), Some(Pending::RvcSelection));
    assert_eq!(state.hub.pending_ticket(), Some(second));
    state.apply(Update::Stopped);
    assert!(state.hub.pending_kind().is_none());
    assert!(!state.apply(Update::RvcSelected(second, Ok(()))));
}

#[test]
fn rune_reactivity_hub_and_settings_share_picker_admission_not_receipts() {
    use super::super::{hub_state::Pending, model_catalog::Receipt, settings_state::Edit};
    use neuromita::settings::InstalledWorkerReference;
    let (mut state, mut commands) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    state.settings = Some(super::super::settings_state::fixture());
    let receipt = Receipt {
        reference: InstalledWorkerReference {
            model_id: "new-tts".into(),
            package_id: "fixture".into(),
        },
        service: AiService::Tts,
        selectable: true,
        selected: false,
        ready: true,
        rvc_available: false,
        rvc_required: false,
        rvc_enabled: false,
    };
    state.hub_select(receipt.clone());
    let Command::SpeechSelectAt(first, selector) = commands.try_recv().unwrap() else {
        panic!("expected Hub speech selection")
    };
    assert!(
        state
            .settings_ui
            .pending_speech_model(AiService::Tts)
            .is_some()
    );
    state.edit_settings(Edit::Model(
        AiService::Tts,
        SpeechModelReference::rust("other-tts", "fixture"),
    ));
    assert!(commands.try_recv().is_err());
    state.edit_settings(Edit::Model(
        AiService::Asr,
        SpeechModelReference::rust("other-asr", "fixture"),
    ));
    let Command::SpeechSelectAt(other, other_selector) = commands.try_recv().unwrap() else {
        panic!("expected independent ASR selection")
    };
    assert!(!state.apply(Update::SpeechSelectionAt(
        first,
        other_selector.clone(),
        Ok(())
    )));
    assert!(state.apply(Update::SpeechSelectionAt(other, other_selector, Ok(()))));
    assert_eq!(state.hub.pending_ticket(), Some(first));
    assert_eq!(state.hub.pending_kind(), Some(Pending::SpeechSelection));
    assert!(state.apply(Update::SpeechSelectionAt(first, selector.clone(), Ok(()))));
    assert!(state.hub.pending_kind().is_none());
    assert!(
        state
            .settings_ui
            .pending_speech_model(AiService::Tts)
            .is_none()
    );
    state.edit_settings(Edit::Model(
        AiService::Tts,
        SpeechModelReference::rust("other-tts", "fixture"),
    ));
    let Command::SpeechSelectAt(second, second_selector) = commands.try_recv().unwrap() else {
        panic!("expected Settings selection")
    };
    state.hub_select(receipt);
    assert!(commands.try_recv().is_err());
    assert!(!state.apply(Update::SpeechSelectionAt(
        first,
        selector,
        Err("retired".into())
    )));
    assert!(
        state
            .settings_ui
            .pending_speech_model(AiService::Tts)
            .is_some()
    );
    state.apply(Update::Stopped);
    assert!(!state.apply(Update::SpeechSelectionAt(second, second_selector, Ok(()))));
    assert!(
        state
            .settings_ui
            .pending_speech_model(AiService::Tts)
            .is_none()
    );
}

#[test]
fn rune_reactivity_hub_catalog_and_voice_receipts_are_independent() {
    use super::super::hub_state::Pending;
    let (mut state, mut commands) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    state.hub_voice_set(VoiceSetAction::Refresh);
    let Command::VoiceSetAt(first, VoiceSetAction::Refresh) = commands.try_recv().unwrap() else {
        panic!("expected VoiceSet refresh")
    };
    assert!(!state.apply(Update::WorkerBrowserAt(
        first,
        Ok(WorkerBrowserUpdate::UpdatesChecked)
    )));
    assert_eq!(state.hub.pending_ticket(), Some(first));
    assert!(state.apply(Update::VoiceSetAt(first, Ok(VoiceSetUpdate::Refreshed))));
    state.hub_check_updates();
    let Command::CheckWorkerUpdates(Some(second)) = commands.try_recv().unwrap() else {
        panic!("expected explicit refresh")
    };
    assert_ne!(first, second);
    state.apply(Update::IndexedCatalog(Box::default()));
    state.apply(Update::WorkerCatalogError("background catalog".into()));
    assert!(!state.apply(Update::VoiceSetAt(first, Err("retired".into()))));
    assert!(!state.apply(Update::WorkerBrowserAt(
        first,
        Ok(WorkerBrowserUpdate::UpdatesChecked)
    )));
    assert_eq!(state.hub.pending_kind(), Some(Pending::Refresh));
    assert_eq!(state.hub.pending_ticket(), Some(second));
    assert!(state.apply(Update::WorkerBrowserAt(
        second,
        Ok(WorkerBrowserUpdate::UpdatesChecked)
    )));
    assert!(state.hub.pending_kind().is_none());
    assert!(!state.apply(Update::WorkerBrowserAt(second, Err("duplicate".into()))));
}

fn numeric_scope_fixture() -> (State, tokio::sync::mpsc::Receiver<Command>) {
    let (mut state, commands) = State::fixture_with_command_channel();
    let mut snapshot = (*super::super::settings_state::fixture()).clone();
    snapshot
        .values
        .speech
        .select_model(
            AiService::Asr,
            Some(SpeechModelReference::rust(
                "whisper_large_v3_turbo",
                "whisper",
            )),
        )
        .unwrap();
    snapshot.values.speech.asr.min_speech_ms = 345;
    state.connection = Connection::Connected("numeric-fixture".into());
    state.hub = super::super::hub_fixture::fixture();
    state.observe_standard(&snapshot.values);
    state.speech.observe(&snapshot.values.speech.asr);
    state.settings = Some(Arc::new(snapshot));
    state.navigate(Page::Settings);
    state.select_settings_tab(Tab::Section(SettingsArea::Asr));
    (state, commands)
}

#[test]
fn retired_asr_toolbar_cannot_issue_commands() {
    use super::super::features::speech::SettingToggle;
    use crate::desktop_common::contracts::SettingsMutation;
    let (mut state, mut commands) = numeric_scope_fixture();
    let asr = &mut Arc::make_mut(state.settings.as_mut().unwrap())
        .values
        .speech
        .asr;
    asr.enabled = true;
    asr.audio_backend = "Wasapi".into();
    asr.device_id = "mic".into();
    state.apply(Update::SpeechDevices(vec![AudioInputDevice {
        backend: "Wasapi".into(),
        id: "mic".into(),
        name: "Mic".into(),
    }]));
    let retired = state.navigation_epoch();
    state.navigate(Page::Home);
    state.navigate(Page::Settings);
    state.select_settings_tab(Tab::Section(SettingsArea::Asr));
    state.refresh_speech_inventory_at(retired);
    state.restart_asr_at(retired);
    state.microphone_test_at(retired, false, "Wasapi", "mic");
    state.toggle_asr_at(retired, SettingToggle::Enabled, true);
    assert!(commands.try_recv().is_err());
    let current = state.navigation_epoch();
    state.refresh_speech_inventory_at(current);
    assert!(matches!(
        commands.try_recv().unwrap(),
        Command::RefreshSpeechInventory
    ));
    state.restart_asr_at(current);
    assert!(matches!(
        commands.try_recv().unwrap(),
        Command::RestartAsrWorker
    ));
    state.microphone_test_at(current, false, "Wasapi", "mic");
    assert!(
        matches!(commands.try_recv().unwrap(), Command::MicrophoneTest(true, backend, device) if backend == "Wasapi" && device == "mic")
    );
    state.toggle_asr_at(current, SettingToggle::Enabled, false);
    assert!(commands.try_recv().is_err());
    state.toggle_asr_at(current, SettingToggle::Enabled, true);
    assert!(matches!(
        commands.try_recv().unwrap(),
        Command::SettingsEdit(_, SettingsMutation::AsrEnabled(false))
    ));
}

#[test]
fn asr_monitor_revalidates_status_and_device() {
    use neuromita::audio::monitor::MonitorSnapshot;
    let (mut state, mut commands) = numeric_scope_fixture();
    let asr = &mut Arc::make_mut(state.settings.as_mut().unwrap())
        .values
        .speech
        .asr;
    asr.audio_backend = "Wasapi".into();
    asr.device_id = "mic".into();
    let epoch = state.navigation_epoch();
    state.microphone_test_at(epoch, false, "Wasapi", "mic");
    assert!(commands.try_recv().is_err(), "missing device");
    state.apply(Update::SpeechDevices(vec![AudioInputDevice {
        backend: "Wasapi".into(),
        id: "mic".into(),
        name: "Mic".into(),
    }]));
    state.microphone_test_at(epoch, false, "Wasapi", "other");
    assert!(commands.try_recv().is_err(), "stale device");
    state.microphone_test_at(epoch, false, "Wasapi", "mic");
    assert!(matches!(
        commands.try_recv().unwrap(),
        Command::MicrophoneTest(true, _, _)
    ));
    state.speech.observe_monitor(MonitorSnapshot {
        running: true,
        ..Default::default()
    });
    state.microphone_test_at(epoch, false, "Wasapi", "mic");
    state.microphone_test_at(epoch, true, "Wasapi", "other");
    assert!(commands.try_recv().is_err());
    state.microphone_test_at(epoch, true, "Wasapi", "mic");
    assert!(matches!(
        commands.try_recv().unwrap(),
        Command::MicrophoneTest(false, _, _)
    ));
}

#[test]
fn rune_reactivity_numeric_asr_step_does_not_publish_rejected_rounded_value() {
    use super::super::features::speech::Number;
    use crate::desktop_common::contracts::SettingsMutation;
    let (mut state, mut commands) = numeric_scope_fixture();
    let epoch = state.navigation_epoch();
    let field = Number::MinSpeech;
    let initial = field.format(345);
    assert!(state.asr_number_enabled(field));
    assert_eq!(state.speech.number(field).text, initial);
    state.commit_asr_number_at(epoch, field, 1);
    let Command::SettingsEdit(ticket, SettingsMutation::Asr(candidate, None)) =
        commands.try_recv().unwrap()
    else {
        panic!("expected ASR settings mutation")
    };
    assert_eq!(
        candidate.min_speech_ms, 395,
        "step from the exact observation, not rounded display"
    );
    assert_eq!(state.speech.number(field).text, initial);
    assert!(state.apply(Update::SettingsReceipt(
        ticket,
        Err("injected rejection".into())
    )));
    assert!(state.settings_ui.pending.is_none());
    assert_eq!(state.speech.number(field).text, initial);
    state.apply_asr_numbers_at(epoch);
    assert!(
        commands.try_recv().is_err(),
        "rejected step must not become a new Apply draft"
    );

    state.speech.number_mut(field).replace_text("0,345000");
    state.commit_asr_number_at(epoch, field, 1);
    let Command::SettingsEdit(ticket, SettingsMutation::Asr(candidate, None)) =
        commands.try_recv().unwrap()
    else {
        panic!("expected ASR settings mutation")
    };
    assert_eq!(candidate.min_speech_ms, 395);
    assert!(state.apply(Update::SettingsReceipt(
        ticket,
        Err("second rejection".into())
    )));
    assert_eq!(state.speech.number(field).text, "0,345000");

    state.commit_asr_number_at(epoch, field, 1);
    let Command::SettingsEdit(ticket, SettingsMutation::Asr(candidate, None)) =
        commands.try_recv().unwrap()
    else {
        panic!("expected ASR settings mutation")
    };
    let mut next = (**state.settings.as_ref().unwrap()).clone();
    next.revision += 1;
    next.values.speech.asr = candidate;
    assert!(!state.apply(Update::SettingsReceipt(ticket, Ok(next.revision))));
    assert!(state.settings_ui.pending.is_some());
    assert_eq!(state.speech.number(field).text, "0,345000");
    state.apply(Update::Administration(Box::new(
        crate::desktop_common::contracts::AdministrationSnapshot {
            settings: Arc::new(next),
            presets: neuromita::presentation::PresetsView {
                assignments: Default::default(),
                revision: 1,
                records: vec![],
                providers: vec![],
                parameters: vec![],
            },
            prompt_sets: vec![],
        },
    )));
    assert!(state.settings_ui.pending.is_none());
    assert_eq!(state.speech.number(field).text, field.format(395));
}

#[test]
fn retired_asr_surface_cannot_mutate_the_shared_numeric_draft() {
    use super::super::features::speech::Number;
    let (mut state, mut commands) = numeric_scope_fixture();
    let epoch = state.navigation_epoch();
    let field = Number::Threshold;
    assert!(state.asr_number_edit(epoch, field).is_some());
    let before = state.speech.number(field).text.clone();
    state.navigate(Page::Home);
    assert!(state.asr_number_edit(epoch, field).is_none());
    state.navigate(Page::Settings);
    state.select_settings_tab(Tab::Section(SettingsArea::Asr));
    assert!(state.asr_number_edit(epoch, field).is_none());
    assert_eq!(state.speech.number(field).text, before);
    assert!(commands.try_recv().is_err());
    let current = state.navigation_epoch();
    state
        .asr_number_edit(current, field)
        .unwrap()
        .replace_text("0.550");
    assert_eq!(state.speech.number(field).text, "0.550");
}

#[test]
fn speech_model_picker_revalidates_mount_and_current_catalog() {
    use crate::desktop_common::contracts::SpeechSelector;
    let (mut state, mut commands) = numeric_scope_fixture();
    let reference = SpeechModelReference::rust("gigaam_v4_rnnt", "gigaam-v3");
    let key = reference.variant_key();
    state
        .hub
        .fixture_catalog_mut()
        .fixture_observation(super::super::model_catalog::CatalogObservation::Ready);
    let retired = state.navigation_epoch();
    state.navigate(Page::Home);
    state.navigate(Page::Settings);
    state.select_settings_tab(Tab::Section(SettingsArea::Asr));
    state.choose_speech_model_at(retired, AiService::Asr, &key);
    assert!(commands.try_recv().is_err());
    let current = state.navigation_epoch();
    let receipt = |state: &mut State, selectable| {
        state
            .hub
            .fixture_catalog_mut()
            .fixture_packages_mut()
            .iter_mut()
            .flat_map(|package| &mut package.models)
            .flat_map(|model| &mut model.receipts)
            .find(|receipt| {
                receipt.service == AiService::Asr && receipt.reference.package_id == "gigaam-v3"
            })
            .unwrap()
            .selectable = selectable;
    };
    receipt(&mut state, false);
    state.choose_speech_model_at(current, AiService::Asr, &key);
    assert!(commands.try_recv().is_err());
    receipt(&mut state, true);
    state.choose_speech_model_at(current, AiService::Asr, &key);
    assert!(
        matches!(commands.try_recv().unwrap(), Command::SpeechSelectAt(_, SpeechSelector::Model(AiService::Asr, selected)) if selected == reference)
    );
    state.choose_speech_model_at(current, AiService::Asr, &key);
    assert!(commands.try_recv().is_err());
}

#[test]
fn speech_picker_scope_rejects_retired_navigation_and_empty_inventory() {
    use super::super::features::speech::InputPicker;
    let (mut state, _) = numeric_scope_fixture();
    let device = AudioInputDevice {
        backend: "Wasapi".into(),
        id: "mic".into(),
        name: "Mic".into(),
    };
    Arc::make_mut(state.settings.as_mut().unwrap())
        .values
        .speech
        .asr
        .audio_backend = "Wasapi".into();
    state.apply(Update::SpeechDevices(vec![device.clone()]));
    let old = state.navigation_epoch();
    assert!(
        state
            .speech_input_combo_at(old, InputPicker::Device)
            .is_some()
    );
    state.apply(Update::SpeechDevices(vec![]));
    assert!(
        state
            .speech_input_combo_at(old, InputPicker::Device)
            .is_none()
    );
    state.apply(Update::SpeechDevices(vec![device]));
    assert!(
        state
            .speech_input_combo_at(old, InputPicker::Device)
            .is_some()
    );
    assert!(!state.speech.picker(InputPicker::Device).is_open());
    state.navigate(Page::Home);
    state.navigate(Page::Settings);
    state.select_settings_tab(Tab::Section(SettingsArea::Asr));
    assert!(
        state
            .speech_input_combo_at(old, InputPicker::Device)
            .is_none()
    );
    assert!(
        state
            .speech_input_combo_at(state.navigation_epoch(), InputPicker::Device)
            .is_some()
    );
}

#[test]
fn speech_picker_inventory_disappearance_does_not_reopen_retired_popup() {
    use super::super::features::speech::InputPicker;
    let (mut state, _) = numeric_scope_fixture();
    let device = AudioInputDevice {
        backend: "Wasapi".into(),
        id: "mic".into(),
        name: "Mic".into(),
    };
    Arc::make_mut(state.settings.as_mut().unwrap())
        .values
        .speech
        .asr
        .audio_backend = "Wasapi".into();
    state.apply(Update::SpeechDevices(vec![device.clone()]));
    let mut rt = runtime(state);
    settle(&mut rt);
    let (x, y) = rt.find("settings-asr-device-value").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    assert!(rt.state.speech.picker(InputPicker::Device).is_open());
    publish(&mut rt, Update::SpeechDevices(vec![]));
    settle(&mut rt);
    assert!(!rt.state.speech.picker(InputPicker::Device).is_open());
    publish(&mut rt, Update::SpeechDevices(vec![device]));
    settle(&mut rt);
    assert!(!rt.state.speech.picker(InputPicker::Device).is_open());
}

#[test]
fn retired_asr_surface_cannot_redirect_the_hub() {
    use super::super::hub_state::Category;
    let (mut state, _commands) = numeric_scope_fixture();
    let retired = state.navigation_epoch();
    state.navigate(Page::Home);
    state.open_asr_catalog_at(retired);
    assert!(state.page == Page::Home);
    state.navigate(Page::Settings);
    state.select_settings_tab(Tab::Section(SettingsArea::Asr));
    state.open_asr_catalog_at(retired);
    assert!(state.page == Page::Settings);
    let current = state.navigation_epoch();
    state.open_asr_catalog_at(current);
    assert!(state.page == Page::AiHub);
    assert!(state.hub.browser().category() == Category::Asr);
    assert!(state.hub.browser().selected().is_none());
}

#[test]
fn rune_reactivity_numeric_asr_apply_rejects_fractional_storage_units_atomically() {
    use super::super::features::speech::Number;
    use crate::desktop_common::contracts::SettingsMutation;
    let (mut state, mut commands) = numeric_scope_fixture();
    let epoch = state.navigation_epoch();
    let initial = state.settings.as_ref().unwrap().values.speech.asr.clone();
    state.speech.number_mut(Number::Delay).replace_text("3,500");
    state
        .speech
        .number_mut(Number::Threshold)
        .replace_text("0.550000001");
    state.apply_asr_numbers_at(epoch);
    assert!(commands.try_recv().is_err());
    assert!(state.error.is_some());
    assert_eq!(state.speech.number(Number::Threshold).text, "0.550000001");
    assert_eq!(state.speech.number(Number::Delay).text, "3,500");
    state
        .speech
        .number_mut(Number::Threshold)
        .replace_text("0.550");
    state.navigate(Page::Home);
    state.navigate(Page::Settings);
    state.select_settings_tab(Tab::Section(SettingsArea::Asr));
    state.apply_asr_numbers_at(epoch);
    assert!(
        commands.try_recv().is_err(),
        "retired page generation applied a draft"
    );
    let epoch = state.navigation_epoch();
    state.hub = super::super::hub_state::Hub::new();
    assert!(!state.asr_number_enabled(Number::Threshold));
    state.commit_asr_number_at(epoch, Number::Threshold, 1);
    state.apply_asr_numbers_at(epoch);
    assert!(
        commands.try_recv().is_err(),
        "unavailable model accepted an advanced edit"
    );
    state.hub = super::super::hub_fixture::fixture();
    state.apply_asr_numbers_at(epoch);
    let Command::SettingsEdit(ticket, SettingsMutation::Asr(candidate, None)) =
        commands.try_recv().unwrap()
    else {
        panic!("expected atomic ASR mutation")
    };
    assert_eq!(candidate.send_delay_ms, 3500);
    assert_eq!(candidate.vad_threshold_milli, 550);
    assert_eq!(
        candidate.min_speech_ms, initial.min_speech_ms,
        "untouched rounded display changed the exact value"
    );
    assert!(commands.try_recv().is_err());
    state.apply(Update::SettingsReceipt(
        ticket,
        Err("atomic apply rejected".into()),
    ));
    assert_eq!(state.speech.number(Number::Delay).text, "3,500");
    assert_eq!(state.speech.number(Number::Threshold).text, "0.550");
}

#[test]
fn rune_reactivity_numeric_standard_preserves_invalid_draft_and_scope() {
    use super::super::standard_state::Number;
    use crate::desktop_common::contracts::SettingsMutation;
    use neuromita::presentation::StandardSettingsEdit;
    let (mut state, mut commands) = numeric_scope_fixture();
    state.select_settings_tab(Tab::General);
    state.set_settings_section_open("chat", true);
    let epoch = state.standard_stamp(super::super::standard_state::StandardSurface::Chat);
    state
        .numeric_ui
        .get_mut(Number::ChatFont)
        .unwrap()
        .replace_text("invalid");
    state.standard_number_at(epoch, Number::ChatFont, 0);
    assert!(state.error.is_some());
    assert_eq!(
        state.numeric_ui.get(Number::ChatFont).unwrap().text,
        "invalid"
    );
    assert!(commands.try_recv().is_err());
    state
        .numeric_ui
        .get_mut(Number::ChatFont)
        .unwrap()
        .replace_text("31");
    state.select_settings_tab(Tab::Section(SettingsArea::Asr));
    state.select_settings_tab(Tab::General);
    state.standard_number_at(epoch, Number::ChatFont, 0);
    assert!(commands.try_recv().is_err());
    assert_eq!(state.numeric_ui.get(Number::ChatFont).unwrap().text, "31");
    state.standard_number_at(
        state.standard_stamp(super::super::standard_state::StandardSurface::Chat),
        Number::ChatFont,
        0,
    );
    let Command::SettingsEdit(
        _,
        SettingsMutation::Standard(_, StandardSettingsEdit::InterfaceFontSize(31)),
    ) = commands.try_recv().unwrap()
    else {
        panic!("expected exact font size mutation")
    };
}

#[test]
fn standard_surface_retirement_and_field_delta_admission() {
    use super::super::{
        features::web::ToolToggle,
        standard_state::{ModelsEdit, Number, StandardSurface},
    };
    use crate::desktop_common::contracts::SettingsMutation;
    use neuromita::presentation::StandardSettingsEdit;
    let (mut state, mut commands) = numeric_scope_fixture();
    state.select_settings_tab(Tab::General);
    state.set_settings_section_open("chat", true);
    let old = state.standard_stamp(StandardSurface::Chat);
    assert!(
        state
            .standard_number_editor_at(old, Number::ChatFont)
            .is_some()
    );
    state.set_settings_section_open("chat", false);
    state.set_settings_section_open("chat", true);
    assert!(
        state
            .standard_number_editor_at(old, Number::ChatFont)
            .is_none()
    );
    state.standard_number_at(old, Number::ChatFont, 1);
    assert!(commands.try_recv().is_err());
    state.select_settings_tab(Tab::Section(SettingsArea::Models));
    state.set_settings_section_open("models-request", true);
    let stamp = state.standard_stamp(StandardSurface::Request);
    let tools = &mut Arc::make_mut(state.settings.as_mut().unwrap()).values.tools;
    tools.enabled = true;
    tools.calculator = false;
    tools.max_depth = 4;
    state.models_edit_at(
        stamp,
        ModelsEdit::Tools {
            field: ToolToggle::Calculator,
            observed: false,
        },
    );
    let Command::SettingsEdit(
        ticket,
        SettingsMutation::Standard(_, StandardSettingsEdit::Tools(next)),
    ) = commands.try_recv().unwrap()
    else {
        panic!("expected tools mutation")
    };
    assert!(next.calculator);
    assert_eq!(next.max_depth, 4);
    state.apply(Update::SettingsReceipt(
        ticket,
        Err("test rejection".into()),
    ));
    use neuromita::generation_contract::SkillLoadingMode;
    state.set_settings_section_open("models-skills", true);
    let skill_stamp = state.standard_stamp(StandardSurface::Skills);
    state.models_edit_at(
        skill_stamp,
        ModelsEdit::SkillMode {
            observed: SkillLoadingMode::OnDemand,
            next: SkillLoadingMode::Eager,
        },
    );
    let Command::SettingsEdit(
        ticket,
        SettingsMutation::Standard(_, StandardSettingsEdit::Tools(next)),
    ) = commands.try_recv().unwrap()
    else {
        panic!("expected skill loading mode mutation")
    };
    assert_eq!(next.skill_loading_mode, SkillLoadingMode::Eager);
    assert_eq!(next.max_depth, 4);
    state.apply(Update::SettingsReceipt(
        ticket,
        Err("test rejection".into()),
    ));
    state.models_edit_at(
        skill_stamp,
        ModelsEdit::Tools {
            field: ToolToggle::LoadSkill,
            observed: false,
        },
    );
    let Command::SettingsEdit(
        ticket,
        SettingsMutation::Standard(_, StandardSettingsEdit::Tools(next)),
    ) = commands.try_recv().unwrap()
    else {
        panic!("expected load_skill mutation")
    };
    assert!(next.load_skill);
    assert_eq!(next.skill_loading_mode, SkillLoadingMode::OnDemand);
    state.apply(Update::SettingsReceipt(
        ticket,
        Err("test rejection".into()),
    ));
    state.retire_standard_surfaces();
    state.models_edit_at(
        stamp,
        ModelsEdit::Tools {
            field: ToolToggle::Calculator,
            observed: false,
        },
    );
    assert!(commands.try_recv().is_err());
}

#[test]
fn rune_reactivity_sandbox_settings_follow_mounted_consumers() {
    let mut state = State::fixture();
    state.preview = false;
    state.connection = Connection::Connected("fixture".into());
    state.navigate(Page::Sandbox);
    let mut rt = runtime(state);
    let mut snapshot = rt.state.settings.as_deref().unwrap().clone();
    administration(&mut rt, &snapshot, 20, vec![]);
    settle(&mut rt);
    let baseline = rt.stats.rebuilds;
    for _ in 0..5 {
        saved_edit(&mut snapshot, |v| v.speech.asr.send_delay_ms += 1);
        administration(&mut rt, &snapshot, 20, vec![]);
        assert_eq!(
            rt.stats.rebuilds, baseline,
            "invisible ASR setting rebuilt Sandbox"
        );
        assert_eq!(
            rt.state.settings.as_ref().unwrap().revision,
            snapshot.revision
        );
    }
    saved_edit(&mut snapshot, |v| v.interface.font_size += 1);
    administration(&mut rt, &snapshot, 20, vec![]);
    assert!(rt.stats.rebuilds > baseline);
    rt.update(|s, _| {
        s.sandbox_ui.set_inspector_open(true);
        s.sandbox_ui
            .set_inspector_tab(crate::desktop::sandbox_state::InspectorTab::Debug);
    });
    settle(&mut rt);
    let baseline = rt.stats.rebuilds;
    saved_edit(&mut snapshot, |v| v.speech.asr.send_delay_ms += 1);
    administration(&mut rt, &snapshot, 20, vec![]);
    assert!(
        rt.stats.rebuilds > baseline,
        "mounted revision diagnostics must observe the update"
    );
    println!(
        "5 hidden settings revisions suppressed; visible typography and mounted diagnostics rebuild"
    );
}

#[test]
fn rune_reactivity_capture_rejects_foreign_and_duplicate_observations() {
    use neuromita::character::CharacterId;
    let mut state = State::fixture();
    state.preview = false;
    state.connection = Connection::Connected("fixture".into());
    state.selection = Some(ChatSelection {
        character: CharacterId::Crazy,
        revision: 1,
    });
    state.navigate(Page::Sandbox);
    let mut rt = runtime(state);
    let inventory = uuid::Uuid::new_v4();
    let current = rt.state.origin().unwrap();
    let view = |status: &str, origin: Option<ChatOrigin>, preview_id| View {
        available: true,
        cameras: vec!["camera".into()],
        camera_ids: vec!["id".into()],
        camera_inventory: inventory,
        busy: false,
        frames: Arc::from([]),
        preview_origin: origin,
        preview_id,
        status: status.into(),
    };
    publish(&mut rt, Update::VideoCapture(view("ready", None, None)));
    settle(&mut rt);
    let baseline = rt.stats.rebuilds;
    publish(&mut rt, Update::VideoCapture(view("ready", None, None)));
    publish(
        &mut rt,
        Update::VideoCapture(view(
            "foreign",
            Some(ChatOrigin {
                selection_revision: current.selection_revision + 1,
                ..current
            }),
            Some(uuid::Uuid::new_v4()),
        )),
    );
    assert_eq!(rt.stats.rebuilds, baseline);
    assert_eq!(rt.state.capture_view().unwrap().status, "ready");
    publish(&mut rt, Update::VideoCapture(view("changed", None, None)));
    assert!(rt.stats.rebuilds > baseline);
    println!(
        "foreign and identical capture observations: no root rebuild; visible status change admitted"
    );
}

#[test]
fn rune_reactivity_sandbox_voice_and_camera_follow_mounted_session() {
    let mut state = State::fixture();
    state.preview = false;
    state.connection = Connection::Connected("fixture".into());
    state.selection = Some(ChatSelection {
        character: neuromita::character::CharacterId::Crazy,
        revision: 1,
    });
    state.navigate(Page::Sandbox);
    let mut rt = runtime(state);
    let mut snapshot = RuntimeSnapshot::default();
    let baseline = rt.stats.rebuilds;
    let status = |phase| ServiceRuntimeStatus {
        phase,
        ..Default::default()
    };
    snapshot
        .services
        .insert(AiService::Tts, status(RuntimePhase::Starting));
    publish(&mut rt, Update::RuntimeStatus(snapshot.clone()));
    assert_eq!(rt.stats.rebuilds, baseline);
    let inventory = uuid::Uuid::new_v4();
    let capture = |ids: Vec<String>| View {
        available: true,
        cameras: ids.clone(),
        camera_ids: ids,
        camera_inventory: inventory,
        busy: false,
        frames: Arc::from([]),
        preview_id: None,
        preview_origin: None,
        status: String::new(),
    };
    publish(
        &mut rt,
        Update::VideoCapture(capture(vec!["chosen".into()])),
    );
    assert_eq!(rt.stats.rebuilds, baseline);
    rt.update(|s, _| {
        let settings = Arc::make_mut(s.settings.as_mut().unwrap());
        settings.values.capture.webcam_allowed = true;
        settings.values.capture.camera.device_id = Some("chosen".into());
        s.sandbox_ui.set_inspector_open(true);
        s.sandbox_ui
            .set_inspector_tab(crate::desktop::sandbox_state::InspectorTab::Session);
    });
    settle(&mut rt);
    let baseline = rt.stats.rebuilds;
    snapshot
        .services
        .insert(AiService::Tts, status(RuntimePhase::WorkerRunning));
    publish(&mut rt, Update::RuntimeStatus(snapshot.clone()));
    publish(
        &mut rt,
        Update::VideoCapture(capture(vec!["chosen".into(), "extra".into()])),
    );
    assert_eq!(rt.stats.rebuilds, baseline);
    snapshot
        .services
        .insert(AiService::Tts, status(RuntimePhase::ModelReady));
    publish(&mut rt, Update::RuntimeStatus(snapshot));
    assert!(rt.stats.rebuilds > baseline);
    let baseline = rt.stats.rebuilds;
    publish(&mut rt, Update::VideoCapture(capture(vec!["extra".into()])));
    assert!(rt.stats.rebuilds > baseline);
    println!(
        "hidden TTS and camera inventory, same-class TTS and unrelated camera: no root rebuild; visible readiness and chosen camera loss invalidate"
    );
}

#[test]
fn rune_reactivity_catalog_voice_hardware_duplicates_and_recovery() {
    use neuromita::{
        ai_runtime::voice_set::{VoiceSetInventory, VoiceSetReference, VoiceSetSummary},
        presentation::hardware::{HardwareDeviceView, HardwareView},
    };
    let voice = |name: &str| {
        Update::VoiceSetInventory(Ok(Box::new(VoiceSetInventory {
            installed: vec![VoiceSetSummary {
                identity: VoiceSetReference {
                    id: "fixture".into(),
                    revision: "a".repeat(64),
                },
                name: name.into(),
                locale: "ru".into(),
                version: "1".into(),
                catalog_verified: true,
            }],
            available: vec![],
            issues: vec![],
        })))
    };
    let hardware = |memory: &str| {
        Update::Hardware(HardwareView {
            devices: vec![HardwareDeviceView {
                name: "Fixture GPU".into(),
                vendor: "NVIDIA",
                cuda: "cuda:0".into(),
                capability: "SM 8.9".into(),
                memory: memory.into(),
            }],
            errors: vec![],
        })
    };
    let mut rt = runtime(State::fixture());
    let before = rt.stats.rebuilds;
    for event in [
        Update::IndexedCatalog(Box::default()),
        Update::IndexedCatalog(Box::default()),
        voice("first"),
        voice("first"),
        hardware("8 GiB"),
        hardware("8 GiB"),
        Update::WorkerCatalogError("fixture failure".into()),
    ] {
        publish(&mut rt, event);
        assert_eq!(rt.stats.rebuilds, before);
    }
    assert!(rt.state.model_catalog().loaded());
    assert_eq!(
        rt.state.model_catalog().catalog_observation().error(),
        Some("fixture failure")
    );
    assert_eq!(
        rt.state.engine_ui.hardware.as_ref().unwrap().devices[0].memory,
        "8 GiB"
    );
    rt.update(|s, _| s.navigate(Page::AiHub));
    settle(&mut rt);
    let before = rt.stats.rebuilds;
    publish(&mut rt, Update::IndexedCatalog(Box::default()));
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert!(
        rt.state
            .model_catalog()
            .catalog_observation()
            .error()
            .is_none()
    );
    let before = rt.stats.rebuilds;
    publish(&mut rt, Update::IndexedCatalog(Box::default()));
    publish(&mut rt, voice("first"));
    assert_eq!(rt.stats.rebuilds, before);
    publish(&mut rt, voice("second"));
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert_eq!(
        rt.state
            .model_catalog()
            .voice_inventory()
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap()
            .installed[0]
            .name,
        "second"
    );
    let before = rt.stats.rebuilds;
    publish(&mut rt, Update::WorkerCatalogError("new failure".into()));
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    let before = rt.stats.rebuilds;
    publish(&mut rt, Update::WorkerCatalogError("new failure".into()));
    publish(&mut rt, voice("second"));
    assert_eq!(rt.stats.rebuilds, before);
    tab(&mut rt, Tab::Section(SettingsArea::AiEngine));
    let before = rt.stats.rebuilds;
    publish(&mut rt, hardware("8 GiB"));
    assert_eq!(rt.stats.rebuilds, before);
    publish(&mut rt, hardware("16 GiB"));
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert_eq!(
        rt.state.engine_ui.hardware.as_ref().unwrap().devices[0].memory,
        "16 GiB"
    );
    rt.update(|s, _| s.engine_ui.refreshing = true);
    settle(&mut rt);
    let before = rt.stats.rebuilds;
    publish(&mut rt, hardware("16 GiB"));
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert!(!rt.state.engine_ui.refreshing);
    let before = rt.stats.rebuilds;
    publish(&mut rt, Update::ReleaseError("shared fault".into()));
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert_eq!(rt.state.error.as_deref(), Some("shared fault"));
    let before = rt.stats.rebuilds;
    publish(&mut rt, Update::AdminError("shared fault".into()));
    assert_eq!(rt.stats.rebuilds, before);
    println!(
        "catalog/voice/hardware: hidden observations and visible exact duplicates suppressed; recovery, changed fields, refresh acknowledgement and shared error invalidate"
    );
}

fn telegram_form() -> (Runtime<State>, SettingsSnapshot) {
    use neuromita::preset_transfer::python_providers::TelegramCredentials;
    let mut state = State::fixture();
    state.preview = false;
    state.connection = Connection::Connected("fixture".into());
    let mut rt = Runtime::new(
        state,
        crate::desktop::view,
        (1440.0, 1600.0),
        Env::new(true, 1.0),
    );
    let mut snapshot = (*crate::desktop::settings_state::fixture()).clone();
    snapshot.values.speech.tts.backend = neuromita::settings::TtsBackend::Telegram;
    snapshot.values.interface.hide_private = false;
    administration(&mut rt, &snapshot, 20, vec![]);
    publish(
        &mut rt,
        Update::TransitionTelegram(Some(TelegramCredentials {
            api_id: "17".into(),
            api_hash: "fixture-hash".into(),
            phone: "12345".into(),
        })),
    );
    tab(&mut rt, Tab::Section(SettingsArea::Voice));
    (rt, snapshot)
}

#[test]
fn rune_telegram_external_privacy_refreshes_fields_and_edit_bindings() {
    use crate::desktop::features::telegram::Field;
    let (mut rt, mut snapshot) = telegram_form();
    let check = |rt: &Runtime<State>, masked: bool| {
        let label = rt.state.t(if masked {
            strings::ref_voice_show_secret()
        } else {
            strings::ref_voice_hide_secret()
        });
        let elements = rt.elements();
        for (field, key) in [
            (Field::ApiId, "api-id"),
            (Field::Hash, "hash"),
            (Field::Phone, "phone"),
        ] {
            let secret = rt.state.telegram().secret(field);
            assert!(secret.expose_secret(|value| !value.is_empty()));
            assert_eq!(secret.is_revealed(), !masked);
            let eye = format!("settings-telegram-{key}-eye");
            assert!(
                elements.iter().any(|e| !e.exiting
                    && e.key.as_deref() == Some(eye.as_str())
                    && e.label.as_deref() == Some(label.as_str())),
                "{eye}"
            );
        }
    };
    check(&rt, false);
    let old = rt.state.telegram_scope().unwrap();
    let before = rt.stats.rebuilds;
    saved_edit(&mut snapshot, |v| v.interface.hide_private = true);
    administration(&mut rt, &snapshot, 20, vec![]);
    assert!(rt.stats.rebuilds > before);
    check(&rt, true);
    assert!(
        rt.state
            .telegram_secret_at(Some(old), Field::Phone)
            .is_none()
    );
    let (x, y) = rt.find("settings-telegram-phone/value/input").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.016);
    assert!(rt.has_secure_focus());
    rt.paste("987");
    rt.frame(0.016);
    assert!(
        rt.state
            .telegram()
            .secret(Field::Phone)
            .expose_secret(|value| value.contains("987"))
    );
    check(&rt, true);
    saved_edit(&mut snapshot, |v| v.interface.hide_private = false);
    administration(&mut rt, &snapshot, 20, vec![]);
    check(&rt, false);
}

#[test]
fn rune_telegram_password_is_masked_until_explicit_reveal() {
    use crate::desktop::features::telegram::Field;
    let (mut rt, _) = telegram_form();
    let eye = "settings-telegram-password-eye";
    assert!(rt.find(eye).is_none());
    publish(
        &mut rt,
        Update::TelegramAuth {
            runtime: neuromita::telegram_admin::TelegramRuntime::Ready,
            phase: 2,
            status: "password".into(),
        },
    );
    settle(&mut rt);
    let (x, y) = rt.find("settings-telegram-password/value/input").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.016);
    rt.paste("fixture-password");
    rt.frame(0.016);
    assert!(!rt.state.telegram().secret(Field::Password).is_revealed());
    for revealed in [true, false] {
        let (x, y) = rt.find(eye).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.016);
        let password = rt.state.telegram().secret(Field::Password);
        assert!(password.expose_secret(|value| value == "fixture-password"));
        assert_eq!(password.is_revealed(), revealed);
        assert!(!rt.a11y_json().contains("fixture-password"));
    }
}

#[test]
fn rune_telegram_privacy_does_not_rebuild_local_voice() {
    let mut rt = runtime(State::fixture());
    let mut snapshot = (**rt.state.settings.as_ref().unwrap()).clone();
    administration(&mut rt, &snapshot, 20, vec![]);
    tab(&mut rt, Tab::Section(SettingsArea::Voice));
    let before = rt.stats.rebuilds;
    saved_edit(&mut snapshot, |v| {
        v.interface.hide_private = !v.interface.hide_private
    });
    administration(&mut rt, &snapshot, 20, vec![]);
    assert_eq!(rt.stats.rebuilds, before);
}

#[test]
fn rune_reactivity_telegram_and_settings_receipts_mounted_matrix() {
    use neuromita::{character::CharacterId, settings::TtsBackend};
    let mut state = State::fixture();
    state.preview = false;
    state.connection = Connection::Connected("fixture".into());
    state.selection = Some(ChatSelection {
        character: CharacterId::Crazy,
        revision: 1,
    });
    let mut rt = runtime(state);
    rt.update(|s, _| {
        let v = &mut Arc::make_mut(s.settings.as_mut().unwrap()).values;
        v.voice.in_launcher = true;
        v.speech.tts.enabled = true;
        v.speech.tts.backend = TtsBackend::Telegram;
        v.game_link.enabled = true;
    });
    settle(&mut rt);
    let before = rt.stats.rebuilds;
    let revision = rt.state.settings.as_ref().unwrap().revision;
    let ticket = uuid::Uuid::new_v4();
    rt.state.settings_ui.begin(ticket);
    publish(
        &mut rt,
        Update::TelegramAuth {
            runtime: neuromita::telegram_admin::TelegramRuntime::Ready,
            phase: 1,
            status: "pending".into(),
        },
    );
    publish(&mut rt, Update::GameLinkSessions(Some(0)));
    publish(&mut rt, Update::SettingsReceipt(ticket, Ok(revision)));
    publish(
        &mut rt,
        Update::SettingsReceipt(ticket, Err("stale".into())),
    );
    assert_eq!(rt.stats.rebuilds, before);
    assert!(rt.state.settings_ui.pending.is_none());
    assert_eq!(rt.state.telegram().phase(), 1);
    rt.update(|s, _| {
        s.navigate(Page::Sandbox);
        s.sandbox_ui.set_inspector_open(true);
        s.sandbox_ui
            .set_inspector_tab(crate::desktop::sandbox_state::InspectorTab::Session);
    });
    settle(&mut rt);
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::TelegramAuth {
            runtime: neuromita::telegram_admin::TelegramRuntime::Ready,
            phase: 2,
            status: "code".into(),
        },
    );
    publish(&mut rt, Update::GameLinkSessions(Some(0)));
    assert_eq!(rt.stats.rebuilds, before);
    publish(
        &mut rt,
        Update::TelegramAuth {
            runtime: neuromita::telegram_admin::TelegramRuntime::Ready,
            phase: 3,
            status: "authorized".into(),
        },
    );
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::TelegramAuth {
            runtime: neuromita::telegram_admin::TelegramRuntime::Ready,
            phase: 3,
            status: "authorized".into(),
        },
    );
    publish(
        &mut rt,
        Update::TelegramAuth {
            runtime: neuromita::telegram_admin::TelegramRuntime::Ready,
            phase: 3,
            status: "authorized again".into(),
        },
    );
    assert_eq!(rt.stats.rebuilds, before);
    assert_eq!(rt.state.telegram().phase(), 3);
    publish(&mut rt, Update::GameLinkSessions(Some(1)));
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    let before = rt.stats.rebuilds;
    publish(&mut rt, Update::GameLinkSessions(Some(2)));
    assert_eq!(rt.stats.rebuilds, before);
    assert_eq!(rt.state.games_ui.link_sessions, Some(2));
    let ticket = uuid::Uuid::new_v4();
    rt.update(|s, _| s.settings_ui.begin(ticket));
    settle(&mut rt);
    let before = rt.stats.rebuilds;
    publish(&mut rt, Update::SettingsReceipt(ticket, Ok(revision)));
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert!(rt.state.settings_ui.pending.is_none());
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::SettingsReceipt(ticket, Err("stale".into())),
    );
    assert_eq!(rt.stats.rebuilds, before);
    rt.update(|s, _| s.navigate(Page::Home));
    settle(&mut rt);
    let ticket = uuid::Uuid::new_v4();
    rt.state.settings_ui.begin(ticket);
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::SettingsReceipt(ticket, Err("hidden save fault".into())),
    );
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert_eq!(rt.state.error.as_deref(), Some("hidden save fault"));
    assert!(rt.state.settings_ui.pending.is_none());
    println!(
        "mounted Session: Telegram authorization, game-link classes and settings completion invalidate; identical/stale/hidden updates do not; hidden error propagates"
    );
}

#[test]
fn rune_reactivity_native_sidebar_api_selection_and_secret_controls() {
    use neuromita::generation::PresetId;
    use rune::{Key, KeyEvent};
    let mut state = State::fixture();
    state.api_ui.observe(super::super::api_state::fixture());
    let mut rt = runtime(state);
    let press = |rt: &mut Runtime<State>, key| {
        rt.key(KeyEvent {
            key,
            mods: Default::default(),
        });
        settle(rt);
    };
    rt.update(|_, tx| tx.focus("nav-settings", true));
    settle(&mut rt);
    press(&mut rt, Key::Enter);
    assert_eq!(rt.state.page, Page::Settings);
    tab(&mut rt, Tab::Section(SettingsArea::Api));
    rt.update(|_, tx| tx.focus("api-select-2", true));
    settle(&mut rt);
    press(&mut rt, Key::Enter);
    assert_eq!(rt.state.api_ui.selected, Some(PresetId(2)));
    rt.update(|_, tx| {
        tx.scroll_into_view("api-key-eye");
        tx.focus("api-key-eye", true);
    });
    settle(&mut rt);
    let before = rt.state.api_ui.draft.key.is_revealed();
    press(&mut rt, Key::Enter);
    assert_ne!(rt.state.api_ui.draft.key.is_revealed(), before);
    assert!(rt.accessibility_action("api-key-eye", rune::rune_a11y::Action::Click, None));
    settle(&mut rt);
    assert_eq!(rt.state.api_ui.draft.key.is_revealed(), before);
    rt.update(|s, _| {
        s.api_ui.test_begin_check();
    });
    settle(&mut rt);
    assert!(
        !rt.elements()
            .iter()
            .find(|e| e.key.as_deref() == Some("api-key-eye"))
            .unwrap()
            .focusable
    );
    let before = rt.state.api_ui.draft.key.is_revealed();
    let _ = rt.accessibility_action("api-key-eye", rune::rune_a11y::Action::Click, None);
    settle(&mut rt);
    assert_eq!(rt.state.api_ui.draft.key.is_revealed(), before);
    rt.update(|s, _| s.api_ui.test_end_check());
    settle(&mut rt);
    rt.update(|_, tx| {
        tx.scroll_into_view("settings-section-api-reserve-keys");
        tx.focus("settings-section-api-reserve-keys", true);
    });
    settle(&mut rt);
    press(&mut rt, Key::Enter);
    assert_eq!(
        rt.state.settings_ui.expanded.get("api-reserve-keys"),
        Some(&true)
    );
    rt.update(|_, tx| tx.scroll_into_view("api-reserve-add"));
    settle(&mut rt);
    let (x, y) = rt.find("api-reserve-add").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    let key = rt
        .elements()
        .iter()
        .find_map(|e| {
            e.key
                .as_ref()
                .filter(|k| k.starts_with("api-reserve-eye-"))
                .cloned()
        })
        .unwrap();
    assert!(rt.accessibility_action(&key, rune::rune_a11y::Action::Click, None));
    settle(&mut rt);
    let remove = key.replace("-eye-", "-remove-");
    assert!(rt.accessibility_action(&remove, rune::rune_a11y::Action::Click, None));
    settle(&mut rt);
    assert!(
        rt.elements()
            .iter()
            .all(|e| e.exiting || e.key.as_deref() != Some(key.as_str()))
    );
    let epoch = rt.state.navigation_epoch();
    let draft = rt.state.api_ui.draft.epoch();
    assert!(rt.state.api_connection_edit_scope(epoch, draft));
    rt.update(|s, _| s.navigate(Page::Home));
    settle(&mut rt);
    assert!(!rt.state.api_connection_edit_scope(epoch, draft));
    println!(
        "native sidebar/preset keyboard, secret keyboard and accessibility action, disabled state and retired page scope"
    );
}

#[test]
fn rune_reactivity_meter_thousand_observation_matrix() {
    use neuromita::audio::monitor::MonitorSnapshot;
    for (viewport, scale) in [((1440.0, 900.0), 1.0), ((1120.0, 680.0), 1.25)] {
        let mut state = State::fixture();
        state.settings = Some(super::super::settings_state::fixture());
        state.preview_asr_streaming(false);
        let mut rt = Runtime::new(state, super::super::view, viewport, Env::new(true, scale));
        rt.add_font(
            include_bytes!("../../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        let sample = |level, peak| {
            Update::MicrophoneTestStatus(MonitorSnapshot {
                running: true,
                device: "Fixture microphone".into(),
                level,
                peak,
                error: None,
            })
        };
        publish(&mut rt, sample(0, 100));
        settle(&mut rt);
        rt.update(|_, tx| tx.scroll_into_view("settings-asr-meter"));
        settle(&mut rt);
        assert!(rt.find("settings-asr-meter").is_some());
        let initial = rt.stats.rebuilds;
        let revision = rt.state.speech.monitor().meter.revision().get();
        let splices = rt.retained_stats().splices;
        let paint_before = format!("{:?}", rt.instances());
        for n in 1..=500 {
            let level = (n % 99 + 1) as u8;
            publish(&mut rt, sample(level, 100));
            publish(&mut rt, sample(level, 100));
            assert_eq!(rt.state.speech.monitor().meter.sample(), [level, 100]);
        }
        assert_eq!(rt.stats.rebuilds, initial);
        assert_eq!(rt.retained_stats().splices, splices);
        assert_eq!(
            rt.state.speech.monitor().meter.revision().get(),
            revision + 500
        );
        assert_ne!(format!("{:?}", rt.instances()), paint_before);
        rt.update(|s, _| s.navigate(Page::Home));
        settle(&mut rt);
        let hidden = rt.stats.rebuilds;
        for n in 1..=500 {
            let level = (n % 99 + 1) as u8;
            publish(&mut rt, sample(level, 90));
            publish(&mut rt, sample(level, 90));
        }
        assert_eq!(rt.stats.rebuilds, hidden);
        assert_eq!(
            rt.state.speech.monitor().meter.revision().get(),
            revision + 1000
        );
        assert_eq!(rt.state.speech.monitor().meter.sample(), [6, 90]);
        rt.update(|s, _| s.navigate(Page::Settings));
        settle(&mut rt);
        assert!(rt.state.speech.monitor().region.is_mounted());
        assert_eq!(rt.state.speech.monitor().meter.sample(), [6, 90]);
        println!(
            "meter matrix DPI={scale}: visible 1000 and hidden 1000 observations, 1000 distinct revisions, no root rebuilds or visible region splices, latest sample retained"
        );
    }
}

#[test]
fn rune_reactivity_lifecycle_and_language_observations_keep_ack_and_deduplicate() {
    let mut rt = runtime(State::fixture());
    let before = rt.stats.rebuilds;
    publish(&mut rt, Update::Connecting);
    assert_eq!(rt.stats.rebuilds, before);
    publish(&mut rt, Update::Connected("fixture".into()));
    assert!(rt.stats.rebuilds > before);
    let before = rt.stats.rebuilds;
    publish(&mut rt, Update::Connected("fixture".into()));
    publish(&mut rt, Update::InterfaceLanguage(Language::Russian));
    assert_eq!(rt.stats.rebuilds, before);
    publish(&mut rt, Update::InterfaceLanguage(Language::English));
    assert!(rt.stats.rebuilds > before);
    assert_eq!(rt.state.locale, LocaleId::english());
    rt.state.pending_language = Some(LocaleId::english());
    let before = rt.stats.rebuilds;
    publish(&mut rt, Update::InterfaceLanguage(Language::English));
    assert!(rt.stats.rebuilds > before);
    assert!(rt.state.pending_language.is_none());
    publish(
        &mut rt,
        Update::InterfaceLanguageError("language failure".into()),
    );
    assert_eq!(rt.state.error.as_deref(), Some("language failure"));
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::InterfaceLanguageError("language failure".into()),
    );
    assert_eq!(rt.stats.rebuilds, before);
    rt.state.pending_language = Some(LocaleId::russian());
    publish(
        &mut rt,
        Update::InterfaceLanguageError("language failure".into()),
    );
    assert!(rt.stats.rebuilds > before);
    assert!(rt.state.pending_language.is_none());
}

#[test]
fn rune_reactivity_native_attachment_menu_roves_and_dispatches_current_owner() {
    let (mut s, mut rx) = State::fixture_with_command_channel();
    s.connection = Connection::Connected("fixture".into());
    s.selection = Some(ChatSelection {
        character: neuromita::character::CharacterId::Crazy,
        revision: 1,
    });
    s.navigate(Page::Sandbox);
    let mut rt = runtime(s);
    rt.update(|s, _| {
        let v = &mut Arc::make_mut(s.settings.as_mut().unwrap()).values.capture;
        v.screen_allowed = false;
        v.webcam_allowed = true;
        v.camera.device_id = Some("camera".into());
        s.observe_capture(View {
            available: true,
            cameras: vec!["fixture camera".into()],
            camera_ids: vec!["camera".into()],
            camera_inventory: uuid::Uuid::new_v4(),
            busy: false,
            frames: Arc::from([]),
            preview_id: None,
            preview_origin: None,
            status: "ready".into(),
        });
    });
    settle(&mut rt);
    let open = |rt: &mut Runtime<State>| {
        let (x, y) = rt.find("sandbox-toggle-capture").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        settle(rt);
        assert!(rt.state.sandbox_ui.attach_menu_open());
    };
    let key = |rt: &mut Runtime<State>, key| {
        rt.key(rune::KeyEvent {
            key,
            mods: Default::default(),
        });
        rt.frame(0.016);
    };
    let file = "sandbox-attachment-menu-item-file";
    let screen = "sandbox-attachment-menu-item-screen";
    let camera = "sandbox-attachment-menu-item-camera";
    open(&mut rt);
    for (id, focusable) in [(file, true), (screen, false), (camera, true)] {
        let item = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(id) && !e.exiting)
            .unwrap();
        assert_eq!(item.role, "menuitem");
        assert_eq!(item.focusable, focusable);
        assert_eq!(rt.presented(id).unwrap().0[3], 32.0);
    }
    rt.update(|_, tx| tx.focus(file, true));
    rt.frame(0.016);
    key(&mut rt, rune::Key::Down);
    assert_eq!(rt.presented_focus_key(), Some(camera));
    key(&mut rt, rune::Key::Up);
    assert_eq!(rt.presented_focus_key(), Some(file));
    key(&mut rt, rune::Key::Escape);
    settle(&mut rt);
    assert!(!rt.state.sandbox_ui.attach_menu_open());
    assert_eq!(rt.presented_focus_key(), Some("sandbox-toggle-capture"));
    open(&mut rt);
    rt.update(|_, tx| tx.focus(file, true));
    rt.frame(0.016);
    key(&mut rt, rune::Key::Enter);
    settle(&mut rt);
    assert!(!rt.state.sandbox_ui.attach_menu_open());
    assert_eq!(rt.file_dialog().unwrap().0, rune::FileDialogKind::Open);
    rt.resolve_file_dialog(None).unwrap();
    settle(&mut rt);
    assert!(rt.state.sandbox_ui.file.is_none());
    open(&mut rt);
    rt.update(|_, tx| tx.focus(file, true));
    rt.frame(0.016);
    key(&mut rt, rune::Key::Down);
    key(&mut rt, rune::Key::Enter);
    settle(&mut rt);
    assert!(!rt.state.sandbox_ui.attach_menu_open());
    assert!(std::iter::from_fn(||rx.try_recv().ok()).any(|c|matches!(c,Command::CaptureAt(_,origin,crate::desktop_common::contracts::capture::Action::SelectedCamera) if Some(origin)==rt.state.origin())));
}

#[test]
fn rune_reactivity_push_to_talk_keeps_hold_release_semantics() {
    let (mut state, mut rx) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    state
        .speech
        .observe_session(neuromita::audio::controller::SpeechSessionObservation {
            manual_hold: true,
            snapshot: neuromita::audio::controller::SpeechSessionSnapshot {
                phase: SpeechSessionPhase::Listening,
                ..Default::default()
            },
            ..Default::default()
        });
    state.selection = Some(ChatSelection {
        character: neuromita::character::CharacterId::Crazy,
        revision: 1,
    });
    let mut rt = runtime(state);
    rt.update(|s, _| {
        let p = &mut Arc::make_mut(s.settings.as_mut().unwrap())
            .values
            .speech
            .asr;
        p.enabled = true;
        p.input_mode = "push_to_talk".into();
    });
    tab(&mut rt, Tab::Section(SettingsArea::Asr));
    let id = "settings-asr-ptt";
    rt.update(|_, tx| tx.scroll_into_view(id));
    settle(&mut rt);
    let physical = |rt: &mut Runtime<State>, pressed, repeat| {
        rt.physical_input(rune::PhysicalInput::Key {
            key: rune::PhysicalKeyCode::Space,
            mods: Default::default(),
            pressed,
            repeat,
            text: None,
            consumed_mods: Default::default(),
        });
        rt.frame(0.016);
    };
    let drain = |rx: &mut tokio::sync::mpsc::Receiver<Command>| {
        std::iter::from_fn(|| rx.try_recv().ok())
            .filter_map(|c| match c {
                Command::SpeechPushToTalk(
                    crate::desktop_common::contracts::SpeechHold::Begin { .. },
                ) => Some(true),
                Command::SpeechPushToTalk(crate::desktop_common::contracts::SpeechHold::End {
                    ..
                }) => Some(false),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let item = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(id))
        .unwrap();
    assert!(item.focusable);
    assert_eq!(item.role, "button");
    rt.update(|_, tx| tx.focus(id, true));
    rt.frame(0.016);
    drain(&mut rx);
    physical(&mut rt, true, false);
    assert_eq!(drain(&mut rx), vec![true]);
    physical(&mut rt, true, true);
    assert!(drain(&mut rx).is_empty());
    physical(&mut rt, false, false);
    assert_eq!(drain(&mut rx), vec![false]);
    rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: Default::default(),
    });
    rt.frame(0.016);
    assert!(drain(&mut rx).is_empty());
    let (x, y) = rt.find(id).unwrap();
    rt.pointer_down(x, y);
    rt.frame(0.016);
    assert_eq!(drain(&mut rx), vec![true]);
    rt.pointer_up(x, y);
    rt.frame(0.016);
    assert_eq!(drain(&mut rx), vec![false]);
    rt.update(|_, tx| tx.focus(id, true));
    rt.frame(0.016);
    physical(&mut rt, true, false);
    assert_eq!(drain(&mut rx), vec![true]);
    rt.physical_input(rune::PhysicalInput::FocusLost);
    rt.frame(0.016);
    let released = drain(&mut rx);
    assert!(!released.is_empty() && released.iter().all(|on| !on));
}

#[test]
fn rune_reactivity_chat_errors_observe_exact_origin_and_keep_shared_scope() {
    let mut s = State::fixture();
    s.selection = Some(ChatSelection {
        character: neuromita::character::CharacterId::Crazy,
        revision: 1,
    });
    let mut rt = runtime(s);
    let origin = rt.state.origin().unwrap();
    let foreign = ChatOrigin {
        selection_revision: origin.selection_revision + 1,
        ..origin
    };
    let before = rt.stats.rebuilds;
    publish(&mut rt, Update::ChatError(foreign, "foreign error".into()));
    assert!(rt.state.error.is_none());
    assert_eq!(rt.stats.rebuilds, before);
    publish(
        &mut rt,
        Update::ChatError(origin, "hidden shared chat error".into()),
    );
    assert_eq!(rt.state.error.as_deref(), Some("hidden shared chat error"));
    assert!(rt.stats.rebuilds > before);
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::ChatError(origin, "hidden shared chat error".into()),
    );
    assert_eq!(rt.stats.rebuilds, before);
    rt.update(|s, _| s.navigate(Page::Sandbox));
    settle(&mut rt);
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::ChatError(origin, "visible shared chat error".into()),
    );
    assert!(rt.stats.rebuilds > before);
    assert!(contains(&rt, "visible shared chat error"));
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::ChatError(origin, "visible shared chat error".into()),
    );
    assert_eq!(rt.stats.rebuilds, before);
}

#[test]
fn rune_reactivity_profile_receipts_preserve_hidden_feedback_and_reject_retired_dialogs() {
    let (mut s, mut rx) = State::fixture_with_command_channel();
    s.connection = Connection::Connected("fixture".into());
    let mut rt = runtime(s);
    tab(&mut rt, Tab::Section(SettingsArea::Characters));
    rt.update(|s, _| {
        s.api_ui.observe(crate::desktop::api_state::fixture());
        s.characters_ui
            .profile_fixture()
            .load(s.api_ui.catalog.as_ref().unwrap());
        s.characters_ui
            .profile_fixture()
            .fixture_prompt("fixture-prompt".into());
        s.character_save();
    });
    settle(&mut rt);
    let (ticket, character) = std::iter::from_fn(|| rx.try_recv().ok())
        .find_map(|command| match command {
            Command::SaveCharacterProfileAt(ticket, character, ..) => Some((ticket, character)),
            _ => None,
        })
        .unwrap();
    assert!(rt.state.characters_ui.profile().pending());
    rt.update(|s, _| s.navigate(Page::Home));
    settle(&mut rt);
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::CharacterProfileReceipt(uuid::Uuid::new_v4(), character, Err("foreign".into())),
    );
    assert_eq!(rt.stats.rebuilds, before);
    assert!(rt.state.characters_ui.profile().pending());
    publish(
        &mut rt,
        Update::CharacterProfileReceipt(ticket, character, Err("hidden profile error".into())),
    );
    assert_eq!(rt.stats.rebuilds, before);
    assert!(!rt.state.characters_ui.profile().pending());
    assert_eq!(
        rt.state.characters_ui.profile().error(),
        Some("hidden profile error")
    );
    assert!(rt.state.error.is_none());
    tab(&mut rt, Tab::Section(SettingsArea::Characters));
    assert!(contains(&rt, "hidden profile error"));
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::CharacterProfileReceipt(ticket, character, Err("duplicate profile error".into())),
    );
    assert_eq!(rt.stats.rebuilds, before);
    rt.update(|s, _| s.character_save());
    settle(&mut rt);
    let next = std::iter::from_fn(|| rx.try_recv().ok())
        .find_map(|command| match command {
            Command::SaveCharacterProfileAt(ticket, ..) => Some(ticket),
            _ => None,
        })
        .unwrap();
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::CharacterProfileReceipt(next, character, Err("visible profile error".into())),
    );
    assert!(rt.stats.rebuilds > before);
    assert!(contains(&rt, "visible profile error"));
    rt.update(|s, _| s.memory_open());
    settle(&mut rt);
    let (memory_ticket, character) = std::iter::from_fn(|| rx.try_recv().ok())
        .find_map(|command| match command {
            Command::CharacterMemory(ticket, character, ..) => Some((ticket, character)),
            _ => None,
        })
        .unwrap();
    rt.update(|s, _| s.navigate(Page::Home));
    settle(&mut rt);
    assert!(rt.state.characters_ui.data.memory().is_none());
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::CharacterMemory(memory_ticket, character, Err("retired memory error".into())),
    );
    assert_eq!(rt.stats.rebuilds, before);
    assert!(rt.state.error.is_none());
}

#[test]
fn rune_reactivity_hub_settings_projection_matches_mounted_picker_and_engine() {
    use super::super::{hub_state::Pending, model_catalog::CatalogObservation};
    use neuromita::{
        ai_runtime::voice_set::{VoiceSetInventory, VoiceSetReference, VoiceSetSummary},
        settings::TtsBackend,
    };
    let (mut state, _commands) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    state.hub = super::super::hub_fixture::fixture();
    state
        .hub
        .fixture_catalog_mut()
        .fixture_observation(CatalogObservation::Ready);
    for model in state
        .hub
        .fixture_catalog_mut()
        .fixture_packages_mut()
        .iter_mut()
        .filter(|p| p.key.package_id == "semantic")
        .flat_map(|p| &mut p.models)
    {
        let service = if model.id == "embedding" {
            AiService::Embedding
        } else {
            AiService::Reranker
        };
        model.receipts.push(super::super::model_catalog::Receipt {
            reference: neuromita::settings::InstalledWorkerReference {
                model_id: model.id.clone(),
                package_id: "semantic".into(),
            },
            service,
            selectable: true,
            selected: false,
            ready: false,
            rvc_available: false,
            rvc_required: false,
            rvc_enabled: false,
        });
    }
    let mut rt = runtime(state);
    tab(&mut rt, Tab::Section(SettingsArea::Asr));
    assert!(
        !rt.state
            .model_catalog()
            .speech_choices(AiService::Asr)
            .is_empty()
    );
    let before = rt.stats.rebuilds;
    publish(&mut rt, Update::NativeError("Hub-only failure".into()));
    publish(
        &mut rt,
        Update::WorkerCatalogError("catalog fault with installed ASR options".into()),
    );
    let selector = SpeechSelector::Model(
        AiService::Tts,
        SpeechModelReference::rust("f5_tts_ru", "f5-tts"),
    );
    let ticket = uuid::Uuid::new_v4();
    rt.state
        .settings_ui
        .begin_speech_selection(ticket, selector.clone());
    publish(
        &mut rt,
        Update::SpeechSelectionAt(ticket, selector.clone(), Ok(())),
    );
    publish(
        &mut rt,
        Update::SpeechSelectionAt(ticket, selector, Err("duplicate".into())),
    );
    publish(
        &mut rt,
        Update::NativeDownloadStatus {
            summary: "start".into(),
            percent: 1,
            active: true,
            cancel_target: None,
        },
    );
    publish(
        &mut rt,
        Update::NativeDownloadStatus {
            summary: "finish".into(),
            percent: 100,
            active: false,
            cancel_target: None,
        },
    );
    assert_eq!(
        rt.stats.rebuilds, before,
        "unrelated Hub fields and TTS receipt rebuilt ASR"
    );
    assert!(
        rt.state
            .settings_ui
            .pending_speech_model(AiService::Tts)
            .is_none()
    );
    assert_eq!(
        rt.state.hub.error.as_deref(),
        Some("catalog fault with installed ASR options")
    );
    let selector = SpeechSelector::Model(
        AiService::Asr,
        SpeechModelReference::rust("whisper_large_v3_turbo", "whisper"),
    );
    let ticket = uuid::Uuid::new_v4();
    rt.update(|s, _| {
        s.settings_ui
            .begin_speech_selection(ticket, selector.clone())
    });
    settle(&mut rt);
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::SpeechSelectionAt(ticket, selector.clone(), Ok(())),
    );
    settle(&mut rt);
    assert!(
        rt.stats.rebuilds > before,
        "mounted picker completion must remove loader"
    );
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::SpeechSelectionAt(ticket, selector.clone(), Err("duplicate".into())),
    );
    assert_eq!(rt.stats.rebuilds, before);
    tab(&mut rt, Tab::Section(SettingsArea::Voice));
    rt.update(|s, _| {
        Arc::make_mut(s.settings.as_mut().unwrap())
            .values
            .speech
            .tts
            .backend = TtsBackend::Api
    });
    settle(&mut rt);
    let voice = |name: &str, available: &str| {
        Update::VoiceSetInventory(Ok(Box::new(VoiceSetInventory {
            installed: vec![VoiceSetSummary {
                identity: VoiceSetReference {
                    id: "ru-voice-set".into(),
                    revision: "c".repeat(64),
                },
                name: name.into(),
                locale: "ru".into(),
                version: "1.0".into(),
                catalog_verified: true,
            }],
            available: vec![VoiceSetSummary {
                identity: VoiceSetReference {
                    id: "available-only".into(),
                    revision: "a".repeat(64),
                },
                name: available.into(),
                locale: "en".into(),
                version: "1.0".into(),
                catalog_verified: true,
            }],
            issues: vec![],
        })))
    };
    let before = rt.stats.rebuilds;
    publish(&mut rt, voice("latest installed", "available one"));
    let mut status = RuntimeSnapshot::default();
    status.services.insert(
        AiService::Tts,
        ServiceRuntimeStatus {
            phase: RuntimePhase::ModelReady,
            active_model: Some(LoadedModel {
                plugin_id: "fixture-tts".into(),
                asset_revision: None,
            }),
            ..Default::default()
        },
    );
    publish(&mut rt, Update::RuntimeStatus(status.clone()));
    publish(
        &mut rt,
        Update::WorkerCatalogError("hidden local backend error".into()),
    );
    assert_eq!(
        rt.stats.rebuilds, before,
        "API backend does not mount native TTS choices or status"
    );
    rt.update(|s, _| {
        Arc::make_mut(s.settings.as_mut().unwrap())
            .values
            .speech
            .tts
            .backend = TtsBackend::Local
    });
    settle(&mut rt);
    assert!(contains(&rt, "latest installed"));
    assert!(contains(&rt, "fixture-tts"));
    let before = rt.stats.rebuilds;
    publish(&mut rt, voice("latest installed", "available two"));
    assert_eq!(
        rt.stats.rebuilds, before,
        "available catalog is not an installed VoiceSet choice"
    );
    assert_eq!(
        rt.state
            .model_catalog()
            .voice_inventory()
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap()
            .available[0]
            .name,
        "available two"
    );
    publish(&mut rt, voice("changed installed", "available two"));
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert!(contains(&rt, "changed installed"));
    let ticket = uuid::Uuid::new_v4();
    rt.state
        .settings_ui
        .begin_speech_selection(ticket, selector.clone());
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::SpeechSelectionAt(ticket, selector, Err("global selector error".into())),
    );
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert_eq!(rt.state.error.as_deref(), Some("global selector error"));
    tab(&mut rt, Tab::Section(SettingsArea::AiEngine));
    let before = rt.stats.rebuilds;
    publish(&mut rt, Update::NativeError("visible Engine error".into()));
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert!(contains(&rt, "visible Engine error"));
    let before = rt.stats.rebuilds;
    publish(&mut rt, Update::NativeError("visible Engine error".into()));
    publish(&mut rt, voice("changed again", "available three"));
    assert_eq!(rt.stats.rebuilds, before);
    publish(
        &mut rt,
        Update::NativeDownloadStatus {
            summary: "start".into(),
            percent: -1,
            active: true,
            cancel_target: None,
        },
    );
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert!(rt.state.hub.busy());
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::NativeDownloadStatus {
            summary: "known".into(),
            percent: 1,
            active: true,
            cancel_target: None,
        },
    );
    publish(
        &mut rt,
        Update::NativeDownloadStatus {
            summary: "progress".into(),
            percent: 5,
            active: true,
            cancel_target: None,
        },
    );
    assert_eq!(
        rt.stats.rebuilds, before,
        "Engine observes busy class, not transfer progress or determinacy"
    );
    publish(
        &mut rt,
        Update::NativeDownloadStatus {
            summary: "complete".into(),
            percent: 100,
            active: false,
            cancel_target: None,
        },
    );
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert!(!rt.state.hub.busy());
    tab(&mut rt, Tab::Section(SettingsArea::Models));
    assert!(
        !rt.state
            .model_catalog()
            .knowledge_choices(AiService::Embedding)
            .is_empty()
    );
    let mut receipt = None;
    rt.update(|s, _| receipt = Some(s.hub.fixture_pending(Pending::VoiceSet)));
    settle(&mut rt);
    let receipt = receipt.unwrap();
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::NativeDownloadStatus {
            summary: "parallel transfer".into(),
            percent: 1,
            active: true,
            cancel_target: None,
        },
    );
    publish(
        &mut rt,
        Update::VoiceSetAt(receipt, Ok(VoiceSetUpdate::Refreshed)),
    );
    assert_eq!(
        rt.stats.rebuilds, before,
        "busy stays true across independent command receipt"
    );
    assert!(rt.state.hub.pending_ticket().is_none());
    publish(
        &mut rt,
        Update::NativeDownloadStatus {
            summary: "complete".into(),
            percent: 100,
            active: false,
            cancel_target: None,
        },
    );
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert!(!rt.state.hub.busy());
    rt.update(|s, _| {
        s.settings_ui.expanded.insert("models-rag", false);
    });
    settle(&mut rt);
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::NativeDownloadStatus {
            summary: "hidden busy".into(),
            percent: 1,
            active: true,
            cancel_target: None,
        },
    );
    publish(&mut rt, Update::IndexedCatalog(Box::default()));
    assert_eq!(
        rt.stats.rebuilds, before,
        "collapsed RAG has no mounted Hub consumer"
    );
    assert!(
        rt.state
            .model_catalog()
            .knowledge_choices(AiService::Embedding)
            .is_empty()
    );
    rt.update(|s, _| {
        s.settings_ui.expanded.insert("models-rag", true);
    });
    settle(&mut rt);
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::WorkerCatalogError("empty catalog failure".into()),
    );
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    println!(
        "Hub settings: ASR/TTS receipt separation, API/local backend, installed vs available voice catalog, engine busy, collapsed RAG, global error all exercised"
    );
}

#[test]
fn rune_reactivity_capture_camera_and_selection_use_mounted_dependencies() {
    use neuromita::character::CharacterId;
    let (mut state, _commands) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    let current = ChatSelection {
        character: CharacterId::Crazy,
        revision: 1,
    };
    state.selection = Some(current);
    eprintln!("camera stage: start runtime");
    let mut rt = runtime(state);
    eprintln!("camera stage: runtime started");
    let inventory = uuid::Uuid::new_v4();
    let origin = rt.state.origin().unwrap();
    let view = |inventory, status: &str, busy, preview_id: Option<uuid::Uuid>| View {
        available: true,
        cameras: vec!["fixture camera".into()],
        camera_ids: vec!["id".into()],
        camera_inventory: inventory,
        busy,
        frames: Arc::from([]),
        preview_origin: preview_id.map(|_| origin),
        preview_id,
        status: status.into(),
    };
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::VideoCapture(view(inventory, "ready", false, None)),
    );
    assert_eq!(rt.stats.rebuilds, before);
    eprintln!("camera stage: images");
    tab(&mut rt, Tab::Section(SettingsArea::Images));
    eprintln!("camera stage: images settled");
    assert!(rt.state.camera_controls_ready());
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::VideoCapture(view(inventory, "ready", false, None)),
    );
    assert_eq!(rt.stats.rebuilds, before);
    publish(
        &mut rt,
        Update::VideoCapture(view(inventory, "ready", true, None)),
    );
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert!(!rt.state.camera_controls_ready());
    eprintln!("camera stage: busy");
    let preview = uuid::Uuid::new_v4();
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::VideoCapture(view(inventory, "ready", true, Some(preview))),
    );
    publish(
        &mut rt,
        Update::VideoCapture(view(inventory, "ready", false, Some(preview))),
    );
    assert_eq!(
        rt.stats.rebuilds, before,
        "preview transitions do not change disabled camera settings"
    );
    assert_eq!(rt.state.capture_view().unwrap().preview_id, Some(preview));
    eprintln!("camera stage: preview");
    let next_inventory = uuid::Uuid::new_v4();
    publish(
        &mut rt,
        Update::VideoCapture(view(next_inventory, "ready", false, Some(preview))),
    );
    settle(&mut rt);
    assert!(
        rt.stats.rebuilds > before,
        "same names but new inventory fence must replace callbacks"
    );
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::VideoCapture(view(next_inventory, "ready", false, None)),
    );
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert!(rt.state.camera_controls_ready());
    eprintln!("camera stage: collapse");
    rt.update(|s, _| {
        s.settings_ui.expanded.insert("images-camera", false);
    });
    settle(&mut rt);
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::VideoCapture(view(next_inventory, "hidden camera status", true, None)),
    );
    assert_eq!(rt.stats.rebuilds, before);
    assert_eq!(
        rt.state.capture_view().unwrap().status,
        "hidden camera status"
    );
    rt.update(|s, _| {
        s.settings_ui.expanded.insert("images-camera", true);
    });
    settle(&mut rt);
    assert!(contains(&rt, "hidden camera status"));
    rt.update(|s, _| s.navigate(Page::Home));
    settle(&mut rt);
    let before = rt.stats.rebuilds;
    let next = ChatSelection {
        character: CharacterId::Kind,
        revision: 2,
    };
    publish(&mut rt, Update::Selection(next));
    publish(&mut rt, Update::Selection(next));
    assert_eq!(rt.stats.rebuilds, before);
    assert_eq!(rt.state.selection, Some(next));
    eprintln!("camera stage: games");
    tab(&mut rt, Tab::Section(SettingsArea::Games));
    eprintln!("camera stage: games settled");
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::Selection(ChatSelection {
            revision: 3,
            ..next
        }),
    );
    assert_eq!(
        rt.stats.rebuilds, before,
        "Games only displays the selected character, not the selection revision"
    );
    publish(
        &mut rt,
        Update::Selection(ChatSelection {
            character: CharacterId::Crazy,
            revision: 4,
        }),
    );
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    println!(
        "capture/selection: inventory fence, ready class, hidden camera section, hidden selection and character change verified"
    );
}

#[test]
fn rune_reactivity_draft_acknowledgement_projects_only_changed_text_or_error() {
    use neuromita::{character::CharacterId, presentation::SpeechDraftSnapshot};
    let (mut state, mut rx) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    let selection = ChatSelection {
        character: CharacterId::Crazy,
        revision: 1,
    };
    state.selection = Some(selection);
    state.navigate(Page::Sandbox);
    let origin = state.origin().unwrap();
    let mut rt = runtime(state);
    let snapshot = |revision, draft: &str| SpeechDraftSnapshot {
        selection,
        revision,
        draft: draft.into(),
    };
    let command = |rx: &mut tokio::sync::mpsc::Receiver<Command>| {
        std::iter::from_fn(|| rx.try_recv().ok())
            .find_map(|command| match command {
                Command::EditDraft(o, ticket, _) => {
                    assert_eq!(o, origin);
                    Some(ticket)
                }
                _ => None,
            })
            .expect("draft command")
    };
    rt.update(|s, _| {
        s.chat.composer_mut().editor_mut().replace_text("draft one");
        s.draft_changed();
    });
    settle(&mut rt);
    let ticket = command(&mut rx);
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::DraftEdited(origin, ticket, Ok(snapshot(1, "draft one"))),
    );
    assert_eq!(
        rt.stats.rebuilds, before,
        "identical acknowledged text is not a render change"
    );
    assert!(!rt.state.chat.composer().awaiting(ticket));
    publish(
        &mut rt,
        Update::DraftEdited(origin, ticket, Err("duplicate".into())),
    );
    assert_eq!(rt.stats.rebuilds, before);
    rt.update(|s, _| s.draft_changed());
    settle(&mut rt);
    let ticket = command(&mut rx);
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::DraftEdited(origin, ticket, Ok(snapshot(2, "normalized visible"))),
    );
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert_eq!(rt.state.chat.composer().editor().text, "normalized visible");
    rt.update(|s, _| {
        s.draft_changed();
        s.navigate(Page::Home);
    });
    settle(&mut rt);
    let ticket = command(&mut rx);
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::DraftEdited(
            ChatOrigin {
                selection_revision: 0,
                ..origin
            },
            ticket,
            Err("stale".into()),
        ),
    );
    assert!(rt.state.chat.composer().awaiting(ticket));
    publish(
        &mut rt,
        Update::DraftEdited(origin, ticket, Ok(snapshot(3, "latest hidden"))),
    );
    assert_eq!(rt.stats.rebuilds, before);
    assert_eq!(rt.state.chat.composer().editor().text, "latest hidden");
    rt.update(|s, _| s.draft_changed());
    settle(&mut rt);
    let ticket = command(&mut rx);
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::DraftEdited(origin, ticket, Err("shared draft fault".into())),
    );
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert!(rt.state.chat.composer().rejected());
    assert_eq!(rt.state.error.as_deref(), Some("shared draft fault"));
    rt.update(|s, _| s.draft_changed());
    settle(&mut rt);
    let ticket = command(&mut rx);
    assert!(
        rt.state.error.is_none(),
        "new dispatch clears the previous shared error"
    );
    publish(&mut rt, Update::ReleaseError("shared draft fault".into()));
    settle(&mut rt);
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::DraftEdited(origin, ticket, Err("shared draft fault".into())),
    );
    assert_eq!(
        rt.stats.rebuilds, before,
        "unchanged shared error and hidden retry state"
    );
    assert!(rt.state.chat.composer().rejected());
    rt.update(|s, _| s.navigate(Page::Sandbox));
    settle(&mut rt);
    assert_eq!(rt.state.chat.composer().editor().text, "latest hidden");
    assert!(rt.find("sandbox-draft-retry").is_some());
}

#[test]
fn rune_reactivity_capture_roster_and_diagnostic_receipts_preserve_scope() {
    use crate::desktop_common::contracts::capture::Action;
    use neuromita::{character::CharacterId, presentation::ChatRoster};
    let (mut state, mut rx) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    let selection = ChatSelection {
        character: CharacterId::Crazy,
        revision: 1,
    };
    state.selection = Some(selection);
    state.observe_capture(View {
        available: true,
        cameras: vec![],
        camera_ids: vec![],
        camera_inventory: uuid::Uuid::new_v4(),
        busy: false,
        frames: Arc::from([]),
        preview_id: None,
        preview_origin: None,
        status: "ready".into(),
    });
    let origin = state.origin().unwrap();
    let mut rt = runtime(state);
    tab(&mut rt, Tab::Section(SettingsArea::Images));
    rt.update(|s, _| s.capture_action(Action::ListCameras));
    settle(&mut rt);
    let ticket = std::iter::from_fn(|| rx.try_recv().ok())
        .find_map(|c| match c {
            Command::CaptureAt(t, o, Action::ListCameras) => {
                assert_eq!(o, origin);
                Some(t)
            }
            _ => None,
        })
        .unwrap();
    assert!(!rt.state.camera_controls_ready());
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::CaptureReceipt(uuid::Uuid::new_v4(), origin, Ok(())),
    );
    publish(
        &mut rt,
        Update::CaptureReceipt(
            ticket,
            ChatOrigin {
                selection_revision: 0,
                ..origin
            },
            Ok(()),
        ),
    );
    assert_eq!(rt.stats.rebuilds, before);
    assert!(!rt.state.camera_controls_ready());
    publish(&mut rt, Update::CaptureReceipt(ticket, origin, Ok(())));
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert!(rt.state.camera_controls_ready());
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::CaptureReceipt(ticket, origin, Err("duplicate".into())),
    );
    assert_eq!(rt.stats.rebuilds, before);
    rt.update(|s, _| {
        s.capture_action(Action::ListCameras);
        s.navigate(Page::Home);
    });
    settle(&mut rt);
    let ticket = std::iter::from_fn(|| rx.try_recv().ok())
        .find_map(|c| match c {
            Command::CaptureAt(t, _, Action::ListCameras) => Some(t),
            _ => None,
        })
        .unwrap();
    let before = rt.stats.rebuilds;
    publish(&mut rt, Update::CaptureReceipt(ticket, origin, Ok(())));
    assert_eq!(rt.stats.rebuilds, before);
    assert!(!rt.state.capture_busy());
    rt.update(|s, _| s.sandbox_select_roster(ChatRoster::single(CharacterId::Kind)));
    settle(&mut rt);
    let ticket = std::iter::from_fn(|| rx.try_recv().ok())
        .find_map(|c| match c {
            Command::SelectRoster(t, o, _) => {
                assert_eq!(o, origin);
                Some(t)
            }
            _ => None,
        })
        .unwrap();
    assert!(!rt.state.sandbox_live());
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::RosterReceipt(uuid::Uuid::new_v4(), origin, Err("foreign".into())),
    );
    assert_eq!(rt.stats.rebuilds, before);
    assert!(!rt.state.sandbox_live());
    publish(
        &mut rt,
        Update::RosterReceipt(ticket, origin, Ok(selection)),
    );
    assert_eq!(rt.stats.rebuilds, before);
    assert!(rt.state.sandbox_live());
    rt.update(|s, _| {
        s.navigate(Page::Sandbox);
        s.sandbox_select_roster(ChatRoster::single(CharacterId::Kind));
    });
    settle(&mut rt);
    let ticket = std::iter::from_fn(|| rx.try_recv().ok())
        .find_map(|c| match c {
            Command::SelectRoster(t, _, _) => Some(t),
            _ => None,
        })
        .unwrap();
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::RosterReceipt(ticket, origin, Err("shared roster fault".into())),
    );
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert!(rt.state.sandbox_live());
    assert_eq!(rt.state.error.as_deref(), Some("shared roster fault"));
    rt.update(|s, _| s.sandbox_diagnostics());
    settle(&mut rt);
    let ticket = std::iter::from_fn(|| rx.try_recv().ok())
        .find_map(|c| match c {
            Command::DiagnosticView(o, t, _) => {
                assert_eq!(o, origin);
                Some(t)
            }
            _ => None,
        })
        .unwrap();
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::DiagnosticView(origin, uuid::Uuid::new_v4(), None),
    );
    assert_eq!(rt.stats.rebuilds, before);
    assert!(!rt.state.sandbox_ui.diagnostics.ready());
    publish(&mut rt, Update::DiagnosticView(origin, ticket, None));
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert!(rt.state.sandbox_ui.diagnostics.ready());
    let before = rt.stats.rebuilds;
    publish(&mut rt, Update::DiagnosticView(origin, ticket, None));
    assert_eq!(rt.stats.rebuilds, before);
    rt.update(|s, _| {
        s.sandbox_diagnostics();
        s.navigate(Page::Home);
    });
    settle(&mut rt);
    let ticket = std::iter::from_fn(|| rx.try_recv().ok())
        .find_map(|c| match c {
            Command::DiagnosticView(_, t, _) => Some(t),
            _ => None,
        })
        .unwrap();
    let before = rt.stats.rebuilds;
    publish(&mut rt, Update::DiagnosticView(origin, ticket, None));
    assert_eq!(rt.stats.rebuilds, before);
    assert!(!rt.state.sandbox_ui.diagnostics.open);
}

#[test]
fn rune_reactivity_runtime_cleanup_receipt_is_local_and_single_use() {
    use super::super::engine_state::{EngineIntent, Maintenance};
    let (mut state, mut rx) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    let mut rt = runtime(state);
    tab(&mut rt, Tab::Section(SettingsArea::AiEngine));
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::NativeRuntimeCleaned(uuid::Uuid::new_v4(), Ok(7)),
    );
    assert_eq!(rt.stats.rebuilds, before);
    assert!(matches!(
        rt.state.engine_ui.cleanup.phase(),
        Maintenance::Idle
    ));
    rt.update(|s, _| {
        s.engine_intent(s.engine_binding(), EngineIntent::Review);
        s.engine_intent(s.engine_binding(), EngineIntent::Confirm);
    });
    settle(&mut rt);
    let first = std::iter::from_fn(|| rx.try_recv().ok())
        .find_map(|c| match c {
            Command::Native(NativeCommand::CleanupNativeRuntime(ticket)) => Some(ticket),
            _ => None,
        })
        .unwrap();
    assert!(
        matches!(rt.state.engine_ui.cleanup.phase(),Maintenance::Running(ticket) if *ticket==first)
    );
    let before = rt.stats.rebuilds;
    publish(&mut rt, Update::NativeRuntimeCleaned(first, Ok(5)));
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert!(matches!(
        rt.state.engine_ui.cleanup.phase(),
        Maintenance::Finished(Ok(5))
    ));
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::NativeRuntimeCleaned(first, Err("duplicate".into())),
    );
    assert_eq!(rt.stats.rebuilds, before);
    assert!(matches!(
        rt.state.engine_ui.cleanup.phase(),
        Maintenance::Finished(Ok(5))
    ));
    rt.update(|s, _| {
        s.engine_intent(s.engine_binding(), EngineIntent::Review);
        s.engine_intent(s.engine_binding(), EngineIntent::Confirm);
        s.navigate(Page::Home);
    });
    settle(&mut rt);
    let second = std::iter::from_fn(|| rx.try_recv().ok())
        .find_map(|c| match c {
            Command::Native(NativeCommand::CleanupNativeRuntime(ticket)) => Some(ticket),
            _ => None,
        })
        .unwrap();
    let before = rt.stats.rebuilds;
    publish(&mut rt, Update::NativeRuntimeCleaned(first, Ok(9)));
    assert_eq!(rt.stats.rebuilds, before);
    assert!(
        matches!(rt.state.engine_ui.cleanup.phase(),Maintenance::Running(ticket) if *ticket==second)
    );
    publish(
        &mut rt,
        Update::NativeRuntimeCleaned(second, Err("hidden maintenance fault".into())),
    );
    assert_eq!(rt.stats.rebuilds, before);
    assert!(
        matches!(rt.state.engine_ui.cleanup.phase(),Maintenance::Finished(Err(error)) if error=="hidden maintenance fault")
    );
    assert!(rt.state.error.is_none());
    tab(&mut rt, Tab::Section(SettingsArea::AiEngine));
    assert!(contains(&rt, "hidden maintenance fault"));
    println!(
        "runtime cleanup: idle/duplicate/foreign receipt rejected, visible terminal rebuild, hidden local error retained"
    );
}

#[test]
fn rune_reactivity_speech_review_receipts_are_selection_scoped_and_hidden() {
    use neuromita::{character::CharacterId, presentation::SpeechReview};
    let (mut state, mut rx) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    let selection = ChatSelection {
        character: CharacterId::Crazy,
        revision: 1,
    };
    state.selection = Some(selection);
    let origin = state.origin().unwrap();
    let mut rt = runtime(state);
    let review = |revision, text: &str| {
        Update::SpeechReview(Some(SpeechReview {
            selection,
            revision,
            text: text.into(),
        }))
    };
    let before = rt.stats.rebuilds;
    publish(&mut rt, review(1, "hidden review"));
    publish(&mut rt, review(1, "hidden review"));
    assert_eq!(rt.stats.rebuilds, before);
    assert_eq!(
        rt.state.speech.review().unwrap().text().text,
        "hidden review"
    );
    rt.update(|s, _| s.navigate(Page::Sandbox));
    settle(&mut rt);
    let before = rt.stats.rebuilds;
    publish(&mut rt, review(1, "hidden review"));
    publish(
        &mut rt,
        Update::SpeechReview(Some(SpeechReview {
            selection: ChatSelection {
                revision: 0,
                ..selection
            },
            revision: 2,
            text: "foreign".into(),
        })),
    );
    assert_eq!(rt.stats.rebuilds, before);
    publish(&mut rt, review(2, "visible new review"));
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert_eq!(
        rt.state.speech.review().unwrap().text().text,
        "visible new review"
    );
    rt.update(|s, _| {
        let scope = s.speech_review_scope();
        s.resolve_speech_review(scope, false);
        s.navigate(Page::Home);
    });
    settle(&mut rt);
    assert!(
        std::iter::from_fn(|| rx.try_recv().ok())
            .any(|c| matches!(c,Command::ResolveSpeechReview(o,2,None) if o==origin))
    );
    let before = rt.stats.rebuilds;
    publish(&mut rt, Update::SpeechReviewResolved(origin, 1, Ok(())));
    assert_eq!(rt.stats.rebuilds, before);
    assert!(rt.state.speech.review().unwrap().pending());
    publish(&mut rt, Update::SpeechReviewResolved(origin, 2, Ok(())));
    assert_eq!(rt.stats.rebuilds, before);
    assert!(rt.state.speech.review().is_none());
    publish(
        &mut rt,
        Update::SpeechReviewResolved(origin, 2, Err("duplicate".into())),
    );
    assert_eq!(rt.stats.rebuilds, before);
    rt.update(|s, _| s.navigate(Page::Sandbox));
    settle(&mut rt);
    publish(&mut rt, review(3, "retry review"));
    settle(&mut rt);
    rt.update(|s, _| {
        let scope = s.speech_review_scope();
        s.resolve_speech_review(scope, false);
        s.navigate(Page::Home);
    });
    settle(&mut rt);
    assert!(
        std::iter::from_fn(|| rx.try_recv().ok())
            .any(|c| matches!(c,Command::ResolveSpeechReview(o,3,None) if o==origin))
    );
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::SpeechReviewResolved(origin, 3, Err("shared review fault".into())),
    );
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert!(!rt.state.speech.review().unwrap().pending());
    assert_eq!(rt.state.error.as_deref(), Some("shared review fault"));
}

#[test]
fn rune_reactivity_audio_inventory_and_session_follow_mounted_consumers() {
    let (mut s, mut rx) = State::fixture_with_command_channel();
    s.connection = Connection::Connected("fixture".into());
    let mut rt = runtime(s);
    rt.update(|s, _| {
        let p = &mut Arc::make_mut(s.settings.as_mut().unwrap())
            .values
            .speech
            .asr;
        p.audio_backend = "Wasapi".into();
        p.device_id = "a".into();
        p.enabled = true;
    });
    settle(&mut rt);
    let device = |backend: &str, id: &str, name: &str| AudioInputDevice {
        backend: backend.into(),
        id: id.into(),
        name: name.into(),
    };
    let mut devices = vec![
        device("Wasapi", "a", "visible microphone"),
        device("Wasapi", "b", "visible microphone"),
        device("DirectShow", "c", "foreign microphone"),
    ];
    let before = rt.stats.rebuilds;
    publish(&mut rt, Update::SpeechDevices(devices.clone()));
    publish(
        &mut rt,
        Update::SpeechSessionStatus(neuromita::audio::controller::SpeechSessionObservation {
            snapshot: SpeechSessionSnapshot {
                phase: SpeechSessionPhase::Listening,
                last_error: None,
            },
            ..Default::default()
        }),
    );
    assert_eq!(rt.stats.rebuilds, before);
    assert_eq!(rt.state.speech.devices(), devices);
    assert_eq!(
        rt.state.speech.session().phase,
        SpeechSessionPhase::Listening
    );
    tab(&mut rt, Tab::Section(SettingsArea::Asr));
    assert!(contains(&rt, "visible microphone"));
    let before = rt.stats.rebuilds;
    publish(&mut rt, Update::SpeechDevices(devices.clone()));
    devices[2].name = "renamed hidden microphone".into();
    devices.push(device("DirectShow", "d", "another hidden microphone"));
    publish(&mut rt, Update::SpeechDevices(devices.clone()));
    assert_eq!(rt.stats.rebuilds, before);
    assert_eq!(rt.state.speech.devices(), devices);
    let (x, y) = rt.find("settings-asr-device-value").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    assert!(
        rt.state
            .speech
            .picker(crate::desktop::features::speech::InputPicker::Device)
            .is_open()
    );
    assert!(contains(&rt, "visible microphone #2"));
    assert!(!contains(&rt, "renamed hidden microphone"));
    let before = rt.stats.rebuilds;
    devices[3].name = "hidden while picker open".into();
    publish(&mut rt, Update::SpeechDevices(devices.clone()));
    assert_eq!(rt.stats.rebuilds, before);
    devices[0].name = "selected renamed microphone".into();
    publish(&mut rt, Update::SpeechDevices(devices.clone()));
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert!(contains(&rt, "selected renamed microphone"));
    assert!(
        rt.state
            .speech
            .picker(crate::desktop::features::speech::InputPicker::Device)
            .is_open()
    );
    // Remove the keyboard-selected device while the popup is mounted. The old ID must not dispatch.
    let before = rt.stats.rebuilds;
    devices.remove(0);
    publish(&mut rt, Update::SpeechDevices(devices.clone()));
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert!(!contains(&rt, "selected renamed microphone"));
    assert_eq!(
        rt.state
            .settings
            .as_ref()
            .unwrap()
            .values
            .speech
            .asr
            .device_id,
        "a"
    );
    rt.key(rune::KeyEvent {
        key: rune::Key::Escape,
        mods: Default::default(),
    });
    settle(&mut rt);
    assert!(
        !rt.state
            .speech
            .picker(crate::desktop::features::speech::InputPicker::Device)
            .is_open()
    );
    assert!(rx.try_recv().is_err());
    let before = rt.stats.rebuilds;
    devices.push(device("ALSA", "e", "new backend"));
    publish(&mut rt, Update::SpeechDevices(devices.clone()));
    settle(&mut rt);
    assert!(
        rt.stats.rebuilds > before,
        "new backend is visible even if its devices are filtered"
    );
    let before = rt.stats.rebuilds;
    let failed = |seconds| SpeechSessionSnapshot {
        phase: SpeechSessionPhase::Failed,
        last_error: Some(format!(
            "ASR failed: native worker timed out during infer after {seconds}s"
        )),
    };
    publish(
        &mut rt,
        Update::SpeechSessionStatus(neuromita::audio::controller::SpeechSessionObservation {
            snapshot: failed(17),
            ..Default::default()
        }),
    );
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert!(contains(&rt, "infer: 17 s."));
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::SpeechSessionStatus(neuromita::audio::controller::SpeechSessionObservation {
            snapshot: failed(17),
            ..Default::default()
        }),
    );
    assert_eq!(rt.stats.rebuilds, before);
    publish(
        &mut rt,
        Update::SpeechSessionStatus(neuromita::audio::controller::SpeechSessionObservation {
            snapshot: failed(23),
            ..Default::default()
        }),
    );
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert!(contains(&rt, "infer: 23 s."));
    rt.update(|s, _| s.navigate(Page::Home));
    settle(&mut rt);
    let before = rt.stats.rebuilds;
    publish(&mut rt, Update::SpeechDevices(vec![]));
    publish(
        &mut rt,
        Update::SpeechSessionStatus(neuromita::audio::controller::SpeechSessionObservation {
            snapshot: failed(31),
            ..Default::default()
        }),
    );
    assert_eq!(rt.stats.rebuilds, before);
    assert!(rt.state.speech.devices().is_empty());
    tab(&mut rt, Tab::Section(SettingsArea::Asr));
    assert!(contains(&rt, "infer: 31 s."));
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some("settings-asr-device-value") && !e.focusable)
    );
    rt.update(|s, _| s.navigate(Page::Sandbox));
    settle(&mut rt);
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::SpeechSessionStatus(neuromita::audio::controller::SpeechSessionObservation {
            snapshot: failed(37),
            ..Default::default()
        }),
    );
    assert_eq!(
        rt.stats.rebuilds, before,
        "Sandbox does not display raw worker timeout detail"
    );
    assert_eq!(rt.state.speech.session(), &failed(37));
    publish(
        &mut rt,
        Update::SpeechSessionStatus(neuromita::audio::controller::SpeechSessionObservation {
            snapshot: SpeechSessionSnapshot {
                phase: SpeechSessionPhase::Listening,
                last_error: None,
            },
            ..Default::default()
        }),
    );
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    let before = rt.stats.rebuilds;
    publish(&mut rt, Update::ReleaseError("shared audio failure".into()));
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert_eq!(rt.state.error.as_deref(), Some("shared audio failure"));
    println!(
        "Audio matrix: hidden inventory/session, duplicate, filtered rename with popup open, selected rename/removal, new backend, ASR timeout detail, Sandbox phase and shared error"
    );
}

#[test]
fn rune_reactivity_character_dialog_receipts_are_scoped_by_ticket_and_operation() {
    use super::super::characters_state::HistoryPending;
    use crate::desktop_common::contracts::{
        CharacterHistoryAction, CharacterHistoryOutcome, CharacterMemoryOutcome, InspectorOutcome,
    };
    use neuromita::{
        character::CharacterId,
        export_publication::ExportPublication,
        presentation::ConversationHistoryPage,
        timeline::{ContextAnchor, selection::TimelineSelection},
    };
    let (mut s, mut rx) = State::fixture_with_command_channel();
    s.connection = Connection::Connected("fixture".into());
    let mut rt = runtime(s);
    tab(&mut rt, Tab::Section(SettingsArea::Characters));
    rt.update(|s, _| s.character_history(0, true));
    settle(&mut rt);
    let (ticket, character) = std::iter::from_fn(|| rx.try_recv().ok())
        .find_map(|c| match c {
            Command::ReadCharacterHistory(ticket, character, ..) => Some((ticket, character)),
            _ => None,
        })
        .unwrap();
    let foreign = CharacterId::ALL
        .into_iter()
        .find(|c| *c != character)
        .unwrap();
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::CharacterHistory(
            ticket.wrapping_add(1),
            character,
            Err("foreign read".into()),
        ),
    );
    publish(
        &mut rt,
        Update::CharacterHistory(ticket, foreign, Err("foreign character".into())),
    );
    publish(
        &mut rt,
        Update::CharacterHistoryAction(
            ticket,
            character,
            Ok(CharacterHistoryOutcome::Exported(
                ExportPublication::Durable,
            )),
        ),
    );
    assert_eq!(rt.stats.rebuilds, before);
    assert_eq!(
        rt.state.characters_ui.data.history().unwrap().pending(),
        Some(HistoryPending::Read(ticket))
    );
    let branch_id = uuid::Uuid::new_v4();
    let page = Box::new(ConversationHistoryPage {
        character,
        at: ContextAnchor {
            branch_id,
            through: 0,
        },
        selection: TimelineSelection {
            branch_id: neuromita::timeline::domain::BranchId(branch_id),
            generation: 1,
        },
        offset: 0,
        total: 0,
        messages: vec![],
    });
    publish(
        &mut rt,
        Update::CharacterHistory(ticket, character, Ok(page)),
    );
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert!(
        rt.state
            .characters_ui
            .data
            .history()
            .unwrap()
            .page()
            .is_some()
    );
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::CharacterHistory(ticket, character, Err("duplicate read".into())),
    );
    assert_eq!(rt.stats.rebuilds, before);
    let click = |rt: &mut Runtime<State>, key: &str| {
        rt.update(|_, tx| tx.scroll_into_view(key));
        settle(rt);
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        settle(rt);
    };
    click(&mut rt, "history-export");
    rt.resolve_file_dialog(Some(std::env::temp_dir().join("fixture-history.json")))
        .unwrap();
    settle(&mut rt);
    let action = std::iter::from_fn(|| rx.try_recv().ok())
        .find_map(|c| match c {
            Command::CharacterHistoryAction(ticket, target, CharacterHistoryAction::Export(..))
                if target == character =>
            {
                Some(ticket)
            }
            _ => None,
        })
        .unwrap();
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::CharacterHistory(action, character, Err("read cannot settle export".into())),
    );
    publish(
        &mut rt,
        Update::CharacterHistoryAction(action, foreign, Err("foreign export".into())),
    );
    assert_eq!(rt.stats.rebuilds, before);
    assert_eq!(
        rt.state.characters_ui.data.history().unwrap().pending(),
        Some(HistoryPending::Export(action))
    );
    publish(
        &mut rt,
        Update::CharacterHistoryAction(
            action,
            character,
            Ok(CharacterHistoryOutcome::Applied(Err(
                "wrong action must not discard page".into(),
            ))),
        ),
    );
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert!(
        rt.state
            .characters_ui
            .data
            .history()
            .unwrap()
            .page()
            .is_some()
    );
    assert!(contains(&rt, "History result identity mismatch"));
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::CharacterHistoryAction(action, character, Err("duplicate action".into())),
    );

    assert_eq!(rt.stats.rebuilds, before);
    click(&mut rt, "history-export");
    rt.resolve_file_dialog(Some(
        std::env::temp_dir().join("fixture-history-uncertain.json"),
    ))
    .unwrap();
    settle(&mut rt);
    let uncertain = std::iter::from_fn(|| rx.try_recv().ok())
        .find_map(|c| match c {
            Command::CharacterHistoryAction(t, target, CharacterHistoryAction::Export(..))
                if target == character =>
            {
                Some(t)
            }
            _ => None,
        })
        .unwrap();
    publish(
        &mut rt,
        Update::CharacterHistoryAction(
            uncertain,
            character,
            Ok(CharacterHistoryOutcome::Exported(
                ExportPublication::PublishedDurabilityUnconfirmed("fixture durability".into()),
            )),
        ),
    );
    settle(&mut rt);
    assert!(contains(
        &rt,
        "Export published; durability unconfirmed: fixture durability"
    ));
    assert!(
        rt.state
            .characters_ui
            .data
            .history()
            .unwrap()
            .page()
            .is_some()
    );
    rt.update(|s, _| s.character_history(0, true));
    settle(&mut rt);
    let next = std::iter::from_fn(|| rx.try_recv().ok())
        .find_map(|c| match c {
            Command::ReadCharacterHistory(t, ..) => Some(t),
            _ => None,
        })
        .unwrap();
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::CharacterHistory(next, character, Err("visible history read error".into())),
    );
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert!(contains(&rt, "visible history read error"));
    rt.update(|s, _| s.character_history(0, true));
    settle(&mut rt);
    let next = std::iter::from_fn(|| rx.try_recv().ok())
        .find_map(|c| match c {
            Command::ReadCharacterHistory(t, ..) => Some(t),
            _ => None,
        })
        .unwrap();
    rt.update(|s, _| s.navigate(Page::Home));
    settle(&mut rt);
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::CharacterHistory(next, character, Err("retired read".into())),
    );
    assert_eq!(rt.stats.rebuilds, before);
    assert!(rt.state.characters_ui.data.history().is_none());
    tab(&mut rt, Tab::Section(SettingsArea::Characters));
    rt.update(|s, _| s.memory_open());
    settle(&mut rt);
    let memory = std::iter::from_fn(|| rx.try_recv().ok())
        .find_map(|c| match c {
            Command::CharacterMemory(t, c, ..) if c == character => Some(t),
            _ => None,
        })
        .unwrap();
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::CharacterMemory(
            uuid::Uuid::new_v4(),
            character,
            Err("foreign memory".into()),
        ),
    );
    publish(
        &mut rt,
        Update::CharacterMemory(memory, foreign, Err("foreign character".into())),
    );
    assert_eq!(rt.stats.rebuilds, before);
    assert!(
        rt.state
            .characters_ui
            .data
            .memory()
            .unwrap()
            .editor()
            .pending()
    );
    publish(
        &mut rt,
        Update::CharacterMemory(
            memory,
            character,
            Ok(CharacterMemoryOutcome::Exported(ExportPublication::Durable)),
        ),
    );
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert!(contains(&rt, "Memory result identity mismatch"));
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::CharacterMemory(memory, character, Err("duplicate memory".into())),
    );
    publish(
        &mut rt,
        Update::MemoryRecallResult(uuid::Uuid::new_v4(), Err("unrequested recall".into())),
    );
    assert_eq!(rt.stats.rebuilds, before);
    rt.update(|s, _| s.memory_open());
    settle(&mut rt);
    let next = std::iter::from_fn(|| rx.try_recv().ok())
        .find_map(|c| match c {
            Command::CharacterMemory(t, ..) => Some(t),
            _ => None,
        })
        .unwrap();
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::CharacterMemory(next, character, Err("visible memory error".into())),
    );
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert!(contains(&rt, "visible memory error"));
    rt.update(|s, _| s.navigate(Page::Home));
    settle(&mut rt);
    tab(&mut rt, Tab::Section(SettingsArea::Characters));
    rt.update(|s, _| {
        s.settings_ui.expanded.insert("characters-history", true);
    });
    settle(&mut rt);
    click(&mut rt, "characters-data-open");
    let inspector = std::iter::from_fn(|| rx.try_recv().ok())
        .find_map(|c| match c {
            Command::CharacterInspector(t, c, ..) if c == character => Some(t),
            _ => None,
        })
        .unwrap();
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::CharacterInspector(
            uuid::Uuid::new_v4(),
            character,
            Err("foreign inspector".into()),
        ),
    );
    publish(
        &mut rt,
        Update::CharacterInspector(inspector, foreign, Err("foreign character".into())),
    );
    assert_eq!(rt.stats.rebuilds, before);
    assert!(!rt.state.characters_ui.data.inspector().unwrap().ready());
    publish(
        &mut rt,
        Update::CharacterInspector(inspector, character, Err("visible inspector error".into())),
    );
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert!(contains(&rt, "visible inspector error"));
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::CharacterInspector(
            inspector,
            character,
            Ok(InspectorOutcome::Exported(ExportPublication::Durable)),
        ),
    );
    assert_eq!(rt.stats.rebuilds, before);
    click(&mut rt, "inspector-refresh");
    let next = std::iter::from_fn(|| rx.try_recv().ok())
        .find_map(|c| match c {
            Command::CharacterInspector(t, ..) => Some(t),
            _ => None,
        })
        .unwrap();
    rt.update(|s, _| s.navigate(Page::Home));
    settle(&mut rt);
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        Update::CharacterInspector(next, character, Err("retired inspector".into())),
    );
    publish(
        &mut rt,
        Update::MemoryRecallResult(uuid::Uuid::new_v4(), Ok(Some("retired recall".into()))),
    );
    assert_eq!(rt.stats.rebuilds, before);
    assert!(rt.state.characters_ui.data.inspector().is_none());
    assert!(rt.state.error.is_none());
    publish(
        &mut rt,
        Update::ReleaseError("shared character failure".into()),
    );
    settle(&mut rt);
    assert!(rt.stats.rebuilds > before);
    assert_eq!(rt.state.error.as_deref(), Some("shared character failure"));
    println!(
        "Character receipt matrix: read/action kind separation, mismatched outcome rejection, duplicate, foreign character, retired dialogs, scoped error and shared failure"
    );
}

#[test]
fn camera_settings_callbacks_are_bound_to_surface_and_inventory() {
    use crate::desktop_common::contracts::capture::{Action, View};
    let (mut state, mut commands) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    state.settings = Some(crate::desktop::settings_state::fixture());
    state.selection = Some(ChatSelection {
        character: neuromita::character::CharacterId::Crazy,
        revision: 1,
    });
    state.chat.fixture_observe_selection();
    state.navigate(Page::Settings);
    state.select_settings_tab(Tab::Section(SettingsArea::Images));
    let first = uuid::Uuid::new_v4();
    let inventory = |id| View {
        available: true,
        cameras: vec!["Camera".into()],
        camera_ids: vec!["id".into()],
        camera_inventory: id,
        busy: false,
        frames: Arc::from([]),
        preview_id: None,
        preview_origin: None,
        status: String::new(),
    };
    assert!(state.observe_capture(inventory(first)));
    let epoch = state.navigation_epoch();
    let mount = state.camera_surface_epoch();
    assert!(state.camera_picker_at(epoch, mount, first).is_some());
    state.set_settings_section_open("images-camera", false);
    assert!(state.camera_picker_at(epoch, mount, first).is_none());
    state.set_settings_section_open("images-camera", true);
    assert_eq!(state.navigation_epoch(), epoch);
    assert_ne!(state.camera_surface_epoch(), mount);
    state.refresh_cameras_at(epoch, mount);
    state.choose_camera_at(epoch, mount, first, Some(0));
    assert!(commands.try_recv().is_err());
    let mount = state.camera_surface_epoch();
    let next = uuid::Uuid::new_v4();
    assert!(state.observe_capture(inventory(next)));
    assert!(state.camera_picker_at(epoch, mount, first).is_none());
    state.choose_camera_at(epoch, mount, first, Some(0));
    assert!(commands.try_recv().is_err());
    assert!(state.camera_picker_at(epoch, mount, next).is_some());
    state.refresh_cameras_at(epoch, mount);
    assert!(matches!(
        commands.try_recv().unwrap(),
        Command::CaptureAt(_, _, Action::ListCameras)
    ));
}

#[test]
fn retired_capture_cancel_cannot_supersede_a_new_operation() {
    use crate::desktop_common::contracts::capture::{Action, View};
    let (mut state, mut commands) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    state.selection = Some(ChatSelection {
        character: neuromita::character::CharacterId::Crazy,
        revision: 1,
    });
    state.chat.fixture_observe_selection();
    state.navigate(Page::Sandbox);
    assert!(state.observe_capture(View {
        available: true,
        cameras: vec![],
        camera_ids: vec![],
        camera_inventory: uuid::Uuid::new_v4(),
        busy: false,
        frames: Arc::from([]),
        preview_id: None,
        preview_origin: None,
        status: String::new(),
    }));
    state.capture_action(Action::ListCameras);
    let Command::CaptureAt(first, origin, Action::ListCameras) = commands.try_recv().unwrap()
    else {
        panic!("first capture action")
    };
    let retired = state.capture_action_revision();
    assert!(state.apply(Update::CaptureReceipt(first, origin, Ok(()))));
    state.capture_action(Action::ListCameras);
    let Command::CaptureAt(second, _, Action::ListCameras) = commands.try_recv().unwrap() else {
        panic!("second capture action")
    };
    assert_ne!(first, second);
    state.discard_capture_at(retired);
    assert!(commands.try_recv().is_err());
    state.discard_capture_at(state.capture_action_revision());
    assert!(matches!(
        commands.try_recv().unwrap(),
        Command::CaptureAt(_, _, Action::Discard)
    ));
    assert!(state.capture_busy());
    assert!(!state.apply(Update::CaptureReceipt(second, origin, Ok(()))));
    assert!(state.capture_busy());
}

#[test]
fn chat_editor_is_fenced_by_navigation_selection_and_pending_submission() {
    let (mut state, mut commands) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    state.selection = Some(ChatSelection {
        character: neuromita::character::CharacterId::Crazy,
        revision: 1,
    });
    state.navigate(Page::Sandbox);
    let first = state.chat_surface_stamp();
    assert!(state.chat_editor_at(first).is_some());
    state.navigate(Page::Home);
    assert!(state.chat_editor_at(first).is_none());
    state.navigate(Page::Sandbox);
    assert!(state.chat_editor_at(first).is_none());
    let second = state.chat_surface_stamp();
    state.chat_editor_at(second).unwrap().replace_text("draft");
    state.draft_changed();
    assert!(
        matches!(commands.try_recv().unwrap(), Command::EditDraft(_, _, text) if text == "draft")
    );
    state.submit_message();
    let Command::SubmitChat(ticket, origin, _) = commands.try_recv().unwrap() else {
        panic!("chat submission")
    };
    assert!(state.chat_editor_at(second).is_none());
    assert!(state.apply(Update::ChatReceipt(ticket, origin, Err("rejected".into()))));
    assert!(state.chat_editor_at(second).is_some());
    assert_eq!(state.chat.composer().editor().text, "draft");
    state.onboarding.requires_consent = true;
    assert!(state.chat_editor_at(second).is_none());
    state.onboarding.requires_consent = false;
    state.apply(Update::Selection(ChatSelection {
        character: neuromita::character::CharacterId::Kind,
        revision: 2,
    }));
    assert!(state.chat_editor_at(second).is_none());
    assert!(state.chat_editor_at(state.chat_surface_stamp()).is_none());
}

#[test]
fn character_profile_callbacks_cannot_reenter_after_selection_or_surface_aba() {
    use super::super::characters_state::Choice;
    use neuromita::{character::CharacterId, generation::PresetId, settings::PresetSelection};
    let (mut s, _rx) = State::fixture_with_command_channel();
    s.connection = Connection::Connected("fixture".into());
    s.settings = Some(super::super::settings_state::fixture());
    s.api_ui.observe(crate::desktop::api_state::fixture());
    s.characters_ui
        .profile_fixture()
        .load(s.api_ui.catalog.as_ref().unwrap());
    s.navigate(Page::Settings);
    s.select_settings_tab(Tab::Section(SettingsArea::Characters));
    s.set_settings_section_open("characters-provider", true);
    let epoch = s.character_surface_epoch();
    s.character_menu_toggle(epoch, Choice::Common);
    let opened = s.character_surface_epoch();
    assert_eq!(s.characters_ui.profile().menu(), Some(Choice::Common));
    s.character_menu_close(opened, Choice::Common);
    s.character_menu_toggle(s.character_surface_epoch(), Choice::Common);
    let reopened = s.character_surface_epoch();
    assert_ne!(opened, reopened);
    s.character_choose_preset(
        opened,
        Choice::Common,
        PresetSelection::Specific(PresetId(2)),
    );
    assert!(!s.characters_ui.profile().dirty());
    s.character_select(CharacterId::Kind);
    s.character_select(CharacterId::Crazy);
    assert!(!s.character_surface_current(reopened));
    let previous = s.character_surface_epoch();
    s.navigate(Page::Home);
    s.navigate(Page::Settings);
    assert!(!s.character_surface_current(previous));
    s.character_toggle_split(previous);
    assert!(!s.characters_ui.profile().split());
}

#[test]
fn rune_voice_backend_and_surface_aba_retire_editor_callbacks() {
    use crate::desktop::{
        features::{cloud_voice::TextField, telegram::Field},
        settings_state::Edit,
    };
    use neuromita::{remote_voice::RemoteVoiceConfig, settings::TtsBackend};
    let mut s = State::fixture();
    s.settings = Some(super::super::settings_state::fixture());
    s.navigate(Page::Settings);
    s.select_settings_tab(Tab::Section(SettingsArea::Voice));
    s.edit_settings(Edit::Backend(TtsBackend::Api));
    s.cloud_voice_ui
        .observe_remote(RemoteVoiceConfig::default());
    let cloud = s.cloud_scope();
    assert!(cloud.is_some());
    assert!(s.cloud_text_at(cloud, TextField::Name).is_some());
    s.edit_settings(Edit::Backend(TtsBackend::Telegram));
    let telegram = s.telegram_scope();
    assert!(telegram.is_some());
    assert!(s.telegram_secret_at(telegram, Field::Hash).is_some());
    s.edit_settings(Edit::Backend(TtsBackend::Api));
    assert!(s.cloud_text_at(cloud, TextField::Name).is_none());
    let cloud = s.cloud_scope();
    assert!(s.cloud_text_at(cloud, TextField::Name).is_some());
    s.select_settings_tab(Tab::Section(SettingsArea::Voice));
    assert!(s.cloud_text_at(cloud, TextField::Name).is_none());
    s.edit_settings(Edit::Backend(TtsBackend::Telegram));
    assert!(s.telegram_secret_at(telegram, Field::Hash).is_none());
    assert!(
        s.telegram_secret_at(s.telegram_scope(), Field::Hash)
            .is_some()
    );
}

#[test]
fn rune_local_voice_callbacks_reject_backend_and_navigation_aba() {
    use crate::desktop::{features::local_voice::Toggle, settings_state::Edit};
    use neuromita::settings::TtsBackend;
    let mut s = State::fixture();
    s.settings = Some(super::super::settings_state::fixture());
    s.navigate(Page::Settings);
    s.select_settings_tab(Tab::Section(SettingsArea::Voice));
    let scope = s.voice_scope();
    assert!(scope.is_some());
    let expected = s
        .settings
        .as_ref()
        .unwrap()
        .values
        .speech
        .tts
        .local_auto_load;
    s.change_voice_volume_at(scope, 43.0, false);
    assert_eq!(s.voice_volume_draft(), Some(43));
    s.edit_settings(Edit::Backend(TtsBackend::Api));
    s.edit_settings(Edit::Backend(TtsBackend::Local));
    assert_eq!(s.voice_volume_draft(), None);
    s.toggle_voice_at(scope, Toggle::Preload, expected);
    assert_eq!(
        s.settings
            .as_ref()
            .unwrap()
            .values
            .speech
            .tts
            .local_auto_load,
        expected
    );
    s.change_voice_volume_at(scope, 43.0, false);
    assert_eq!(s.voice_volume_draft(), None);
    let current = s.voice_scope();
    assert_ne!(scope, current);
    s.select_settings_tab(Tab::Section(SettingsArea::Voice));
    assert!(s.voice_set_picker_at(current).is_none());
    s.choose_voice_backend_at(current, TtsBackend::Api);
    assert_eq!(
        s.settings.as_ref().unwrap().values.speech.tts.backend,
        TtsBackend::Local
    );
    s.toggle_voice_at(s.voice_scope(), Toggle::Preload, expected);
    assert_eq!(
        s.settings
            .as_ref()
            .unwrap()
            .values
            .speech
            .tts
            .local_auto_load,
        !expected
    );
}

#[test]
fn rune_voice_set_admission_uses_current_inventory_not_rendered_choices() {
    use neuromita::ai_runtime::voice_set::{VoiceSetInventory, VoiceSetReference, VoiceSetSummary};
    let (mut s, mut commands) = State::fixture_with_command_channel();
    s.settings = Some(super::super::settings_state::fixture());
    s.connection = Connection::Connected("fixture".into());
    s.navigate(Page::Settings);
    s.select_settings_tab(Tab::Section(SettingsArea::Voice));
    let entry = |id: &str| VoiceSetSummary {
        identity: VoiceSetReference {
            id: id.into(),
            revision: "a".repeat(64),
        },
        name: id.into(),
        locale: "ru".into(),
        version: "1.0".into(),
        catalog_verified: true,
    };
    let old = entry("old");
    let current = entry("current");
    let inventory = |installed| {
        Update::VoiceSetInventory(Ok(Box::new(VoiceSetInventory {
            installed,
            available: vec![],
            issues: vec![],
        })))
    };
    s.apply(inventory(vec![entry("old"), entry("current")]));
    let scope = s.voice_scope();
    assert!(s.voice_set_picker_at(scope).is_some());
    while commands.try_recv().is_ok() {}
    s.apply(inventory(vec![entry("current")]));
    assert!(
        s.voice_set_picker_at(scope).is_some(),
        "remaining choice keeps control available"
    );
    s.choose_voice_set_at(
        scope,
        &format!("{}@{}", old.identity.id, old.identity.revision),
    );
    assert!(commands.try_recv().is_err());
    s.choose_voice_set_at(
        scope,
        &format!("{}@{}", current.identity.id, current.identity.revision),
    );
    assert!(
        matches!(commands.try_recv(), Ok(Command::SpeechSelectAt(_, SpeechSelector::VoiceSet(reference))) if reference == current.identity)
    );
    assert!(
        s.voice_set_picker_at(scope).is_none(),
        "pending selection closes picker"
    );
}

#[test]
fn rune_preset_connection_bindings_reject_selection_provider_tab_and_section_aba() {
    use crate::desktop::api_state::Field;
    use neuromita::generation::PresetId;
    let mut s = State::fixture();
    s.api_ui.observe(crate::desktop::api_state::fixture());
    s.navigate(Page::Settings);
    s.select_settings_tab(Tab::Section(SettingsArea::Api));
    let nav = s.navigation_epoch();
    let first = s.api_ui.draft.epoch();
    assert!(s.api_field_edit(nav, first, Field::Name).is_some());
    s.api_ui.select(PresetId(2));
    s.api_ui.select(PresetId(1));
    assert!(s.api_field_edit(nav, first, Field::Name).is_none());
    let provider = s.api_ui.draft.epoch();
    s.api_ui.choose_template("ollama");
    s.api_ui.choose_template("gemini");
    assert!(s.api_field_edit(nav, provider, Field::Model).is_none());
    let tab = s.api_ui.draft.epoch();
    let connection_scope = s.api_action_scope();
    s.api_select_editor_tab(connection_scope, true);
    s.api_select_editor_tab(connection_scope, false);
    assert!(s.api_workspace_read().generation);
    let generation = s.api_ui.draft.epoch();
    assert!(s.api_field_edit(nav, generation, Field::Timeout).is_some());
    assert!(s.api_field_edit(nav, generation, Field::Name).is_none());
    s.api_select_editor_tab(s.api_action_scope(), false);
    assert!(!s.api_workspace_read().generation);
    assert!(s.api_field_edit(nav, tab, Field::Name).is_none());
    s.set_settings_section_open("api-reserve-keys", true);
    let section = s.api_ui.draft.epoch();
    assert!(s.api_section_scope(nav, section, "api-reserve-keys"));
    s.set_settings_section_open("api-reserve-keys", false);
    s.set_settings_section_open("api-reserve-keys", true);
    assert!(!s.api_section_scope(nav, section, "api-reserve-keys"));
    assert!(s.api_section_scope(nav, s.api_ui.draft.epoch(), "api-reserve-keys"));
}

#[test]
fn rune_preset_imported_text_number_switches_without_loop_and_modal_honors_cancel() {
    use crate::desktop::api_state::{Field, Target};
    use neuromita::generation::{PresetId, parameter_schema};
    let (mut state, _rx) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    state.settings = Some(super::super::settings_state::fixture());
    let mut catalog = crate::desktop::api_state::fixture();
    let mut doc = parameter_schema::for_provider("compatible").unwrap();
    assert!(doc.schema.fields.iter().any(|f| f.id == "max_tokens"));
    doc.values
        .insert("max_tokens".into(), serde_json::json!("5000"));
    catalog.records[2].parameters = Some(doc.clone());
    state.api_ui.observe(catalog);
    let mut rt = Runtime::new(
        state,
        super::super::view,
        (984.0, 721.0),
        Env::new(true, 1.0),
    );
    tab(&mut rt, Tab::Section(SettingsArea::Api));
    rt.update(|s, _| s.api_request_target(Target::Select(PresetId(3))));
    settle(&mut rt);
    assert!(!rt.state.api_ui.dirty());
    assert_eq!(rt.state.api_ui.draft.parameters.document(), Some(doc));
    rt.update(|s, _| s.api_request_target(Target::Select(PresetId(2))));
    settle(&mut rt);
    assert_eq!(rt.state.api_ui.selected, Some(PresetId(2)));
    rt.update(|s, _| {
        s.api_request_target(Target::Select(PresetId(3)));
        s.api_ui.field_mut(Field::Name).replace_text("edited");
        s.api_request_target(Target::Select(PresetId(2)));
    });
    settle(&mut rt);
    for button in ["api-switch-cancel", "api-discard-switch"] {
        assert!(rt.find("api-unsaved-layer").is_some());
        assert!(rt.accessibility_action(button, rune::rune_a11y::Action::Click, None));
        settle(&mut rt);
        assert!(rt.state.api_ui.target().is_none());
        assert!(rt.find("api-unsaved-layer").is_none());
        if button == "api-switch-cancel" {
            assert!(rt.state.api_ui.dirty());
            assert_eq!(rt.state.api_ui.selected, Some(PresetId(3)));
            rt.update(|s, _| s.api_request_target(Target::Select(PresetId(2))));
            settle(&mut rt);
        }
    }
    assert_eq!(rt.state.api_ui.selected, Some(PresetId(2)));
    assert!(!rt.state.api_ui.dirty());
}

#[test]
fn rune_preset_active_delete_controls_fit_a_compact_window() {
    for size in [(984.0, 721.0), (1120.0, 680.0), (1440.0, 900.0)] {
        let (mut state, mut commands) = State::fixture_with_command_channel();
        state.connection = Connection::Connected("fixture".into());
        state.settings = Some(super::super::settings_state::fixture());
        let mut rt = Runtime::new(state, super::super::view, size, Env::new(true, 1.0));
        tab(&mut rt, Tab::Section(SettingsArea::Api));
        rt.update(|s, _| s.api_ui.preview_active_deletion());
        settle(&mut rt);
        while commands.try_recv().is_ok() {}
        let details = rt
            .state
            .api_deletion_details(neuromita::generation::PresetId(1))
            .unwrap();
        let name = rt.state.t(neuromita::character::character_definition(
            neuromita::character::CharacterId::Crazy,
        )
        .name);
        assert_eq!(details.matches(&name).count(), 1, "{details}");
        for role in [
            crate::desktop::strings::api_deletion_reply(),
            crate::desktop::strings::api_deletion_reaction(),
            crate::desktop::strings::api_deletion_initiative(),
        ] {
            assert!(details.contains(&rt.state.t(role)));
        }
        let panel = rt.presented("api-editor").unwrap().0;
        let impact = rt.presented("api-delete-impact").unwrap().0;
        let consent = rt.presented("api-delete-consent").unwrap().0;
        assert!(impact[3] > 0.0 && impact[1] + impact[3] <= consent[1]);
        let caption = rt.presented("api-delete-consent-label").unwrap().0;
        assert!(
            caption[0] + caption[2] <= panel[0] + panel[2],
            "{caption:?} outside {panel:?}"
        );
        assert!(rt.presented("api-connection-scroll").is_none());
        for key in ["api-delete-consent", "api-delete-yes", "api-delete-no"] {
            let rect = rt
                .presented(key)
                .unwrap_or_else(|| panic!("missing {key} at {size:?}"))
                .0;
            assert!(
                rect[1] >= panel[1]
                    && rect[3] >= 24.0
                    && rect[1] + rect[3] <= (panel[1] + panel[3]).min(size.1) + 1.0
                    && rect[0] + rect[2] <= size.0 + 1.0,
                "{key}: {rect:?}, {panel:?}, {size:?}"
            );
        }
        assert!(rt.accessibility_action("api-delete-no", rune::rune_a11y::Action::Click, None));
        settle(&mut rt);
        assert!(rt.state.api_ui.delete().is_none());
        assert!(commands.try_recv().is_err());
    }
}

#[test]
fn rune_preset_deletion_shows_localized_direct_assignment_and_replacement() {
    use neuromita::character::{CharacterId, character_definition};
    use neuromita::generation::PresetId;
    use neuromita::settings::PresetSelection;
    let mut s = State::fixture_with_command_channel().0;
    let mut catalog = crate::desktop::api_state::fixture();
    let actor = CharacterId::ALL[0];
    catalog.assignments.active = Some(PresetId(1));
    catalog
        .assignments
        .characters
        .entry(actor)
        .or_default()
        .react = PresetSelection::Specific(PresetId(2));
    s.api_ui.observe(catalog);
    assert!(s.api_delete_requires_consent(PresetId(2)));
    s.locale = neuromita::localization::LocaleId::english();
    let detail = s.api_deletion_details(PresetId(2)).unwrap();
    assert!(
        detail.contains(&format!(
            "Reaction (direct) — {}",
            s.t(character_definition(actor).name)
        )),
        "{detail}"
    );
    assert!(detail.contains("Google AI Studio"));
    assert!(!detail.contains("inherited"));
}

#[test]
fn rune_preset_deletion_distinguishes_fallback_only_and_last_record() {
    use neuromita::generation::{FallbackPreset, PresetId};
    let mut s = State::fixture_with_command_channel().0;
    let mut catalog = crate::desktop::api_state::fixture();
    catalog.records[0].fallbacks.push(FallbackPreset {
        preset_id: PresetId(2),
    });
    s.api_ui.observe(catalog.clone());
    assert!(s.api_delete_requires_consent(PresetId(2)));
    let detail = s.api_deletion_details(PresetId(2)).unwrap();
    assert!(detail.contains("Google AI Studio"));
    assert!(!detail.contains(&s.t(crate::desktop::strings::api_deletion_move())));
    catalog.revision += 1;
    catalog.records.truncate(1);
    catalog.records[0].fallbacks.clear();
    s.api_ui.observe(catalog);
    assert!(s.api_delete_requires_consent(PresetId(1)));
    assert_eq!(
        s.api_deletion_details(PresetId(1)).unwrap(),
        s.t(crate::desktop::strings::api_deletion_last())
    );
}

#[test]
fn rune_preset_unused_deletion_only_requires_the_explicit_delete_button() {
    use crate::desktop::api_state::PresetMenuAction;
    use crate::desktop_common::contracts::PresetEditorAction;
    use neuromita::generation::PresetId;
    let (mut s, mut commands) = State::fixture_with_command_channel();
    s.connection = Connection::Connected("fixture".into());
    let mut catalog = crate::desktop::api_state::fixture();
    catalog.assignments.active = Some(PresetId(1));
    s.api_ui.observe(catalog);
    s.navigate(Page::Settings);
    s.select_settings_tab(Tab::Section(SettingsArea::Api));
    while commands.try_recv().is_ok() {}
    let id = PresetId(2);
    assert!(!s.api_delete_requires_consent(id));
    assert!(s.api_delete_requires_consent(PresetId(1)));
    assert!(s.api_deletion_details(id).unwrap().is_empty());
    s.api_open_menu(s.api_action_scope(), id);
    s.api_menu_choose(s.api_action_scope(), id, PresetMenuAction::RequestDelete);
    assert!(commands.try_recv().is_err());
    s.api_confirm_delete(s.api_action_scope(), id);
    assert!(
        matches!(commands.try_recv(), Ok(Command::PresetEditor(_, PresetEditorAction::Delete(plan))) if plan.id == id)
    );
}

#[test]
fn rune_preset_operation_callbacks_reject_menu_and_confirmation_aba() {
    use crate::desktop::api_state::PresetMenuAction;
    use crate::desktop_common::contracts::PresetEditorAction;
    use neuromita::generation::PresetId;
    let (mut s, mut commands) = State::fixture_with_command_channel();
    s.connection = Connection::Connected("fixture".into());
    let mut catalog = crate::desktop::api_state::fixture();
    catalog.assignments.active = Some(PresetId(2));
    s.api_ui.observe(catalog);
    s.navigate(Page::Settings);
    s.select_settings_tab(Tab::Section(SettingsArea::Api));
    while commands.try_recv().is_ok() {}
    let id = PresetId(2);
    let scope = s.api_action_scope();
    s.api_open_menu(scope, id);
    let old_menu = s.api_action_scope();
    s.api_close_menu(old_menu, id);
    s.api_open_menu(s.api_action_scope(), id);
    s.api_menu_choose(old_menu, id, PresetMenuAction::Move(-1));
    assert!(commands.try_recv().is_err());
    assert_eq!(s.api_ui.menu(), Some(id));
    s.api_menu_choose(s.api_action_scope(), id, PresetMenuAction::RequestDelete);
    let old_confirm = s.api_action_scope();
    assert_eq!(s.api_ui.delete(), Some(id));
    s.api_toggle_delete_confirmation(old_confirm, id, false);
    assert!(
        s.api_ui.delete_checked(),
        "catalog consent is independent of settings"
    );
    s.api_cancel_delete(s.api_action_scope(), id);
    s.api_open_menu(s.api_action_scope(), id);
    s.api_menu_choose(s.api_action_scope(), id, PresetMenuAction::RequestDelete);
    s.api_confirm_delete(old_confirm, id);
    assert!(commands.try_recv().is_err());
    assert_eq!(s.api_ui.delete(), Some(id));
    assert!(
        !s.api_ui.delete_checked(),
        "reopened confirmation must not inherit consent"
    );
    let unchecked = s.api_action_scope();
    s.api_confirm_delete(unchecked, id);
    assert!(commands.try_recv().is_err());
    s.api_toggle_delete_confirmation(old_confirm, id, false);
    assert!(
        !s.api_ui.delete_checked(),
        "stale checkbox may not give consent"
    );
    s.api_toggle_delete_confirmation(unchecked, id, false);
    s.api_confirm_delete(unchecked, id);
    assert!(commands.try_recv().is_err(), "stale button may not delete");
    s.api_confirm_delete(s.api_action_scope(), id);
    assert!(
        matches!(commands.try_recv(), Ok(Command::PresetEditor(_, PresetEditorAction::Delete(plan))) if plan.id == id)
    );
}

#[test]
fn rune_preset_save_switch_uses_admitted_target_and_latest_catalog() {
    use crate::desktop::api_state::{Field, Target};
    use crate::desktop_common::contracts::{PresetEditorAction, PresetEditorOutcome};
    use neuromita::generation::PresetId;
    let (mut s, mut commands) = State::fixture_with_command_channel();
    s.connection = Connection::Connected("fixture".into());
    s.api_ui.observe(crate::desktop::api_state::fixture());
    s.navigate(Page::Settings);
    s.select_settings_tab(Tab::Section(SettingsArea::Api));
    while commands.try_recv().is_ok() {}
    s.api_ui.field_mut(Field::Name).replace_text("saved draft");
    s.api_request_target(Target::Select(PresetId(2)));
    let old = s.api_action_scope();
    s.api_save();
    let Ok(Command::PresetEditor(ticket, PresetEditorAction::Save(id, 1, _))) = commands.try_recv()
    else {
        panic!("expected save");
    };
    assert_eq!(id, PresetId(1));
    s.api_cancel_switch(old, Target::Select(PresetId(2)));
    s.api_request_target(Target::Select(PresetId(3)));
    assert_eq!(s.api_ui.target(), Some(Target::Select(PresetId(2))));
    let mut latest = crate::desktop::api_state::fixture();
    latest.revision = 3;
    latest.records[0].name = "saved draft".into();
    latest.records[1].name = "newest second".into();
    s.api_ui.observe(latest);
    let mut older = crate::desktop::api_state::fixture();
    older.revision = 2;
    older.records[0].name = "saved draft".into();
    assert!(!s.apply(Update::PresetEditor(
        ticket,
        Ok(Box::new(PresetEditorOutcome {
            selected: Some(PresetId(3)),
            catalog: older.clone()
        }))
    )));
    assert!(s.api_ui.busy());
    assert!(s.apply(Update::PresetEditor(
        ticket,
        Ok(Box::new(PresetEditorOutcome {
            selected: Some(id),
            catalog: older
        }))
    )));
    assert!(!s.api_ui.busy());
    assert_eq!(s.api_ui.selected, Some(PresetId(2)));
    assert_eq!(s.api_ui.field(Field::Name).text, "newest second");
    assert!(s.api_ui.target().is_none());
    assert!(!s.apply(Update::PresetEditor(ticket, Err("duplicate".into()))));
}

#[test]
fn rune_preset_probe_cancel_and_selection_scopes_reject_reopened_results() {
    use neuromita::generation::preset_probe::ProbeModel;
    let (mut s, mut commands) = State::fixture_with_command_channel();
    s.connection = Connection::Connected("fixture".into());
    s.api_ui.observe(crate::desktop::api_state::fixture());
    s.navigate(Page::Settings);
    s.select_settings_tab(Tab::Section(SettingsArea::Api));
    while commands.try_recv().is_ok() {}
    let nav = s.navigation_epoch();
    let old_ticket = s.api_ui.test_begin_check();
    s.api_cancel_check_at(nav, old_ticket);
    assert!(
        matches!(commands.try_recv(), Ok(Command::CancelPresetCheck(ticket)) if ticket == old_ticket)
    );
    let ticket = s.api_ui.test_begin_check();
    s.api_cancel_check_at(nav, old_ticket);
    assert_eq!(s.api_ui.checking(), Some(ticket));
    assert!(commands.try_recv().is_err());
    assert!(!s.apply(Update::PresetChecked(old_ticket, Err("old".into()))));
    let models = || {
        vec![
            ProbeModel {
                id: "alpha".into(),
                ..Default::default()
            },
            ProbeModel {
                id: "beta".into(),
                ..Default::default()
            },
        ]
    };
    assert!(s.apply(Update::PresetChecked(ticket, Ok(models()))));
    let epoch = s.api_ui.probe_epoch();
    let table = s.api_ui.models_ui.epoch();
    assert!(s.api_probe_table_scope(nav, epoch, table));
    assert!(s.api_ui.select_probe_model("api-model-option-beta"));
    s.api_ui.models_ui.table.select("api-model-option-alpha");
    let data = s.api_ui.probe_result().unwrap().as_ref().unwrap();
    assert_eq!(s.api_ui.models_ui.selected(data), Some("beta"));
    s.api_ui.models_ui.search.replace_text("alpha");
    s.api_ui.refresh_model_table();
    assert!(!s.api_probe_table_scope(nav, epoch, table));
    assert!(!s.api_ui.select_probe_model("api-model-option-beta"));
    s.api_ui.close_probe();
    s.api_ui.show_probe(Ok(models()));
    assert!(!s.api_probe_scope(nav, epoch));
    assert!(s.api_probe_scope(nav, s.api_ui.probe_epoch()));
}

#[test]
fn rune_native_probe_header_press_does_not_cross_publication() {
    let mut state = State::fixture();
    state.api_ui.observe(crate::desktop::api_state::fixture());
    let mut rt = runtime(state);
    tab(&mut rt, Tab::Section(SettingsArea::Api));
    rt.update(|s, _| {
        s.api_ui
            .show_probe(Ok(crate::desktop::api_models::preview_models()))
    });
    settle(&mut rt);
    let publication = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find_map(|e| {
                e.key
                    .filter(|k| !e.exiting && k.starts_with("api-models-publication-"))
            })
            .unwrap()
    };
    let first = publication(&rt);
    let header = "api-models-list/viewport/content/header/context";
    let (x, y) = rt.find(header).unwrap();
    let before = rt.presented("api-models-list").unwrap().0;
    rt.pointer_down(x, y);
    rt.frame(0.016);
    rt.update(|s, _| s.api_ui.refresh_model_table());
    rt.frame(0.016);
    rt.frame(0.016);
    assert_ne!(publication(&rt), first);
    assert!(rt.find(&first).is_none());
    rt.pointer_up(x, y);
    rt.frame(0.016);
    assert_eq!(
        rt.state.api_ui.models_ui.table.sort(),
        Some(("model", rune_kit::SortDir::Ascending))
    );
    settle(&mut rt);
    assert_eq!(
        rt.presented("api-models-list").unwrap().0,
        before,
        "same publication geometry must remain stable"
    );
    let (x, y) = rt.find(header).unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    assert_eq!(
        rt.state.api_ui.models_ui.table.sort().map(|(key, _)| key),
        Some("context")
    );
}

#[test]
fn rune_updater_confirmation_callbacks_reject_review_navigation_and_connection_aba() {
    use crate::desktop::features::native_update::Action;
    use neuromita::updater::check::{NativeDownloadResult as D, NativeUpdateResult as U};
    let (mut state, mut rx) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    let mut rt = runtime(state);
    tab(&mut rt, Tab::Section(SettingsArea::Updates));
    let scope = rt.state.updater_scope();
    rt.update(|s, _| s.updater_action(scope, Action::Check));
    let Command::CheckNativeUpdate(check) = rx.try_recv().unwrap() else {
        panic!("expected check")
    };
    publish(
        &mut rt,
        Update::NativeUpdateChecked(
            check,
            Ok(U::Available {
                tag: "v9.0.0".into(),
                asset_name: "fixture.zip".into(),
            }),
        ),
    );
    rt.update(|s, _| s.updater_action(scope, Action::Download));
    assert!(
        rx.try_recv().is_err(),
        "pre-check action cannot use newly available release"
    );
    let scope = rt.state.updater_scope();
    rt.update(|s, _| s.updater_action(scope, Action::Download));
    let Command::DownloadNativeUpdate(download) = rx.try_recv().unwrap() else {
        panic!("expected download")
    };
    let receipt = D::Verified {
        tag: "v9.0.0".into(),
        asset_name: "fixture.zip".into(),
        sha256: "a".repeat(64),
        size: 1234,
        reused: true,
    };
    publish(
        &mut rt,
        Update::NativeUpdateDownloaded(download, Ok(receipt.clone())),
    );
    let scope = rt.state.updater_scope();
    rt.update(|s, _| s.updater_action(scope, Action::Review));
    let first = rt.state.updater_scope();
    rt.update(|s, _| s.updater_action(first, Action::Cancel));
    let scope = rt.state.updater_scope();
    rt.update(|s, _| s.updater_action(scope, Action::Review));
    rt.update(|s, _| {
        s.updater_action(first, Action::Confirm);
        s.updater_action(first, Action::Cancel);
    });
    assert!(rx.try_recv().is_err());
    assert_eq!(rt.state.updater().review(), Some(&receipt));
    let second = rt.state.updater_scope();
    tab(&mut rt, Tab::General);
    tab(&mut rt, Tab::Section(SettingsArea::Updates));
    let scope = rt.state.updater_scope();
    rt.update(|s, _| s.updater_action(scope, Action::Review));
    rt.update(|s, _| s.updater_action(second, Action::Confirm));
    assert!(rx.try_recv().is_err());
    let before_reconnect = rt.state.updater_scope();
    publish(&mut rt, Update::Connecting);
    publish(&mut rt, Update::Connected("fixture".into()));
    let scope = rt.state.updater_scope();
    rt.update(|s, _| s.updater_action(scope, Action::Review));
    rt.update(|s, _| s.updater_action(before_reconnect, Action::Confirm));
    assert!(rx.try_recv().is_err());
    let scope = rt.state.updater_scope();
    rt.update(|s, _| s.updater_action(scope, Action::Confirm));
    let Command::PrepareNativeUpdate(ticket, actual) = rx.try_recv().unwrap() else {
        panic!("expected preparation")
    };
    assert_eq!(actual, receipt);
    rt.update(|s, _| s.navigate(Page::Home));
    publish(
        &mut rt,
        Update::NativeUpdatePrepared(ticket, Err("background prepare failure".into())),
    );
    assert_eq!(
        rt.state.updater().error(),
        Some("background prepare failure")
    );
}

#[test]
fn rune_beat_cache_callbacks_bind_exact_operation_and_folder_setting_epoch() {
    use crate::desktop::features::beat_cache::Action;
    let (mut state, mut rx) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    let mut settings = (*crate::desktop::settings_state::fixture()).clone();
    settings.values.beats = neuromita::settings::BeatSettings {
        enabled: true,
        media_root: Some(std::env::temp_dir().join("beat-epoch-a")),
    };
    state.settings = Some(Arc::new(settings.clone()));
    let mut rt = runtime(state);
    tab(&mut rt, Tab::Section(SettingsArea::Games));
    rt.update(|s, _| s.set_settings_section_open("game-beat", true));
    let Command::BeatCache(refresh, false) = rx.try_recv().unwrap() else {
        panic!("expected entry refresh")
    };
    publish(
        &mut rt,
        Update::BeatFinished(refresh, None, Err("fixture".into())),
    );
    let first_scope = rt.state.beat_scope();
    rt.update(|s, _| s.beat_action(first_scope, Action::Index));
    let Command::BeatCache(first, true) = rx.try_recv().unwrap() else {
        panic!("expected first index")
    };
    let first_cancel = rt.state.beat_scope();
    publish(
        &mut rt,
        Update::BeatFinished(first, Some(Ok(Default::default())), Err("fixture".into())),
    );
    let scope = rt.state.beat_scope();
    rt.update(|s, _| s.beat_action(scope, Action::Index));
    let Command::BeatCache(next, true) = rx.try_recv().unwrap() else {
        panic!("expected second index")
    };
    let scope = rt.state.beat_scope();
    rt.update(|s, _| {
        s.beat_action(first_cancel, Action::Cancel(first));
        s.beat_action(scope, Action::Cancel(first));
    });
    assert!(rx.try_recv().is_err());
    rt.update(|s, _| s.beat_action(scope, Action::Cancel(next)));
    assert!(matches!(rx.try_recv().unwrap(), Command::CancelBeatIndex(id) if id == next));
    publish(
        &mut rt,
        Update::BeatFinished(next, Some(Err("cancelled".into())), Err("fixture".into())),
    );
    let expected = settings.values.beats.clone();
    let folder_scope = rt.state.beat_folder_scope();
    rt.update(|s, tx| s.choose_beat_folder(folder_scope, expected.clone(), tx));
    settle(&mut rt);
    assert!(rt.state.beats().folder_pending());
    assert_eq!(rt.file_dialog().unwrap().0, rune::FileDialogKind::Folder);
    saved_edit(&mut settings, |v| {
        v.beats.media_root = Some(std::env::temp_dir().join("beat-epoch-b"))
    });
    administration(&mut rt, &settings, 1, vec![]);
    saved_edit(&mut settings, |v| v.beats = expected.clone());
    administration(&mut rt, &settings, 1, vec![]);
    assert!(!rt.state.beats().folder_pending());
    rt.resolve_file_dialog(Some(std::env::temp_dir().join("stale-choice")))
        .unwrap();
    settle(&mut rt);
    assert!(rx.try_recv().is_err());
    assert_ne!(rt.state.beat_folder_scope(), folder_scope);
    rt.update(|s, tx| s.choose_beat_folder(folder_scope, expected.clone(), tx));
    assert!(rt.file_dialog().is_none());
    let scope = rt.state.beat_folder_scope();
    rt.update(|s, tx| s.choose_beat_folder(scope, expected.clone(), tx));
    settle(&mut rt);
    rt.resolve_file_dialog(None).unwrap();
    settle(&mut rt);
    assert!(!rt.state.beats().folder_pending());
    assert!(rx.try_recv().is_err());
}

#[test]
fn settings_tab_actions_reject_previous_mount_after_return() {
    let mut s = State::fixture();
    assert!(s.navigate_settings(Tab::General));
    let old = s.settings_navigation().unwrap().lease;
    assert!(s.navigate_settings(Tab::Section(SettingsArea::Asr)));
    assert!(s.navigate_settings(Tab::General));
    s.settings_tab_intent(old, Tab::Section(SettingsArea::Asr));
    assert_eq!(s.settings_navigation().unwrap().active, Tab::General);
    let new = s.settings_navigation().unwrap().lease;
    s.settings_tab_intent(new, Tab::Section(SettingsArea::Asr));
    assert_eq!(
        s.settings_navigation().unwrap().active,
        Tab::Section(SettingsArea::Asr)
    );
}

#[test]
fn logs_background_work_follows_owners_and_keeps_cancellation_visible() {
    use super::activity::Activity;
    use crate::desktop::resource_state::LogsIntent;
    let mut s = State::fixture();
    s.navigate(Page::Logs);
    let ticket = uuid::Uuid::new_v4();
    assert!(s.beat_ui.begin(ticket, true));
    let mut rt = runtime(s);
    let download = |active| Update::NativeDownloadStatus {
        summary: "fixture".into(),
        percent: 5,
        active,
        cancel_target: None,
    };
    publish(&mut rt, download(true));
    settle(&mut rt);
    assert!(rt.presented("logs-job-model").is_some());
    assert!(rt.presented("logs-job-beats").is_some());
    super::api_acceptance::Screenshots::new().capture(&mut rt, "logs-background");
    let binding = rt.state.logs_read().unwrap().binding;
    publish(&mut rt, download(false));
    settle(&mut rt);
    assert!(rt.presented("logs-job-model").is_none());
    let mut tx = rune::Tx::default();
    rt.state
        .logs_intent(binding, LogsIntent::Activity(Activity::Model), &mut tx);
    assert_eq!(rt.state.mount().page(), Some(Page::Logs));
    assert!(rt.state.beat_ui.cancellation_requested(ticket));
    assert!(
        rt.state
            .activities()
            .contains(&Some(Activity::StoppingBeats))
    );
    rt.state
        .logs_intent(binding, LogsIntent::Activity(Activity::Beats), &mut tx);
    assert_eq!(rt.state.mount().page(), Some(Page::Logs));
    rt.state.logs_intent(
        binding,
        LogsIntent::Activity(Activity::StoppingBeats),
        &mut tx,
    );
    assert_eq!(
        rt.state.mount().settings(),
        Some(Tab::Section(SettingsArea::Games))
    );
    assert!(rt.state.beat_cache_mounted());
    assert_eq!(rt.state.beat_ui.ticket(), Some(ticket));
}

#[test]
fn logs_actions_reject_old_source_and_mount() {
    use crate::desktop::resource_state::LogsIntent;
    let mut s = State::fixture();
    s.navigate(Page::Logs);
    s.log_ui.bind("a.log".into());
    let old = s.logs_read().unwrap().binding;
    s.log_ui.bind("b.log".into());
    s.log_ui.bind("a.log".into());
    s.logs_intent(old, LogsIntent::Diagnostics, &mut rune::Tx::default());
    assert_eq!(s.mount().page(), Some(Page::Logs));
    let old = s.logs_read().unwrap().binding;
    s.navigate(Page::Home);
    s.navigate(Page::Logs);
    s.logs_intent(old, LogsIntent::Diagnostics, &mut rune::Tx::default());
    assert_eq!(s.mount().page(), Some(Page::Logs));
    let current = s.logs_read().unwrap().binding;
    s.logs_intent(current, LogsIntent::Diagnostics, &mut rune::Tx::default());
    assert_eq!(s.mount().page(), Some(Page::Sandbox));
}

#[test]
fn wiki_article_actions_reject_retired_history_and_mount() {
    use crate::desktop::wiki_state::WikiIntent;
    let mut s = State::fixture();
    s.navigate(Page::Wiki);
    let original = s.wiki_read().unwrap().binding;
    let mut tx = rune::Tx::default();
    s.wiki_intent(original, WikiIntent::Open("getting-started.md"), &mut tx);
    assert_eq!(s.wiki_read().unwrap().current.id, "getting-started.md");
    let current = s.wiki_read().unwrap().binding;
    s.wiki_intent(current, WikiIntent::Back, &mut tx);
    s.wiki_intent(original, WikiIntent::Open("getting-started.md"), &mut tx);
    assert_eq!(s.wiki_read().unwrap().current.id, "index.md");
    let old = s.wiki_read().unwrap().binding;
    s.navigate(Page::Home);
    s.navigate(Page::Wiki);
    s.wiki_intent(old, WikiIntent::Open("getting-started.md"), &mut tx);
    assert_eq!(s.wiki_read().unwrap().current.id, "index.md");
}

#[test]
fn section_leases_retire_on_reopen_and_ancestor_collapse() {
    let (mut state, _) = numeric_scope_fixture();
    state.select_settings_tab(Tab::Section(SettingsArea::Games));
    state.set_settings_section_open("game-beat", true);
    state.set_settings_section_open("beats-cache", true);
    let parent = state
        .settings_section_read("game-beat", false)
        .binding
        .unwrap();
    let child = state
        .settings_section_read("beats-cache", true)
        .binding
        .unwrap();
    state.settings_section_intent(parent);
    assert!(!state.settings_section_open("game-beat", false));
    assert!(!state.admits_section(child));
    assert!(
        state
            .settings_section_read("beats-cache", true)
            .binding
            .is_none()
    );
    let closed = state
        .settings_section_read("game-beat", false)
        .binding
        .unwrap();
    state.settings_section_intent(closed);
    state.settings_section_intent(parent);
    assert!(state.settings_section_open("game-beat", false));
    assert!(!state.admits_section(child));
    assert!(
        state.admits_section(
            state
                .settings_section_read("beats-cache", true)
                .binding
                .unwrap()
        )
    );
}

#[test]
fn language_picker_rejects_retired_disclosure_and_navigation() {
    let (mut state, _) = numeric_scope_fixture();
    state.select_settings_tab(Tab::Section(SettingsArea::Language));
    let old = state.language_picker_read().unwrap().binding;
    assert!(state.language_picker_at(old).is_some());
    state.set_settings_section_open("language", false);
    state.set_settings_section_open("language", true);
    assert!(state.language_picker_at(old).is_none());
    let current = state.language_picker_read().unwrap().binding;
    assert!(state.language_picker_at(current).is_some());
    state.navigate(Page::Home);
    assert!(state.language_picker_at(current).is_none());
}

#[test]
fn standard_game_control_rejects_retired_stamp_and_preserves_latest_fields() {
    use super::super::{
        features::standard_controls::{ControlEdit, MinigameField},
        standard_state::StandardSurface,
    };
    use crate::desktop_common::contracts::SettingsMutation;
    use neuromita::presentation::StandardSettingsEdit;
    let (mut state, mut commands) = numeric_scope_fixture();
    state.select_settings_tab(Tab::Section(SettingsArea::Games));
    assert!(matches!(
        commands.try_recv().unwrap(),
        Command::BeatCache(_, false)
    ));
    {
        let values = &mut Arc::make_mut(state.settings.as_mut().unwrap()).values;
        values.minigames.enabled = true;
        values.minigames.chess = true;
        values.minigames.sea_battle = false;
    }
    let old = state.standard_stamp(StandardSurface::Minigames);
    state.set_settings_section_open("game-minigames", false);
    state.set_settings_section_open("game-minigames", true);
    let action = ControlEdit::Minigame {
        field: MinigameField::Chess,
        observed: true,
    };
    state.standard_control_at(old, action);
    assert!(commands.try_recv().is_err());
    let fresh = state.standard_stamp(StandardSurface::Minigames);
    state.standard_control_at(fresh, action);
    assert!(
        matches!(commands.try_recv().unwrap(), Command::SettingsEdit(_, SettingsMutation::Standard(_, StandardSettingsEdit::Minigames(next))) if next.enabled && !next.chess && !next.sea_battle)
    );
}

#[test]
fn sandbox_inspector_rejects_reopened_debug_and_session_actions() {
    use super::super::{
        features::standard_controls::ControlEdit,
        sandbox_state::{InspectorIntent, InspectorTab},
    };
    let (mut state, mut commands) = numeric_scope_fixture();
    state.selection = Some(ChatSelection {
        character: neuromita::character::CharacterId::Crazy,
        revision: 1,
    });
    state.navigate(Page::Sandbox);
    state.open_sandbox_diagnostics();
    let old = state.chat_visibility_binding();
    state.inspector_intent(state.inspector_binding(), InspectorIntent::Close);
    state.open_sandbox_diagnostics();
    let show = state
        .settings
        .as_ref()
        .unwrap()
        .values
        .interface
        .chat_presentation
        .show_system_messages;
    state.chat_visibility_at(old, ControlEdit::ChatSystem { observed: show });
    assert!(commands.try_recv().is_err());
    state.inspector_intent(
        state.inspector_binding(),
        InspectorIntent::Select(InspectorTab::Session),
    );
    let session = state.inspector_binding();
    state.inspector_intent(session, InspectorIntent::Select(InspectorTab::Debug));
    state.inspector_intent(
        state.inspector_binding(),
        InspectorIntent::Select(InspectorTab::Session),
    );
    let game = state.settings.as_ref().unwrap().values.game_link.enabled;
    let edit = ControlEdit::GameLink { observed: game };
    state.sandbox_capability_at(session, edit);
    assert!(commands.try_recv().is_err());
    state.sandbox_capability_at(state.inspector_binding(), edit);
    assert!(matches!(
        commands.try_recv().unwrap(),
        Command::SettingsEdit(_, _)
    ));
}

#[test]
fn sandbox_submit_rejects_old_draft_and_same_path_attachment_publications() {
    let (mut state, mut commands) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    state.selection = Some(ChatSelection {
        character: neuromita::character::CharacterId::Crazy,
        revision: 1,
    });
    state.navigate(Page::Sandbox);
    state
        .chat
        .composer_mut()
        .editor_mut()
        .replace_text("old draft");
    state.draft_changed();
    assert!(matches!(
        commands.try_recv().unwrap(),
        Command::EditDraft(..)
    ));
    let old = state.submit_binding();
    assert!(old.is_some());
    state
        .chat
        .composer_mut()
        .editor_mut()
        .replace_text("new draft");
    state.draft_changed();
    assert!(matches!(
        commands.try_recv().unwrap(),
        Command::EditDraft(..)
    ));
    state.submit_at(old);
    assert!(commands.try_recv().is_err());
    let origin = state.origin().unwrap();
    state.stage_file(origin, "same.txt".into());
    let old = state.submit_binding();
    let id = state.staged_file().unwrap().id;
    assert!(old.is_some());
    state.stage_file(origin, "same.txt".into());
    state.discard_staged_file(state.chat_surface_stamp(), id);
    assert!(state.staged_file().is_some());
    state.submit_at(old);
    assert!(commands.try_recv().is_err());
    state.submit_at(state.submit_binding());
    assert!(matches!(
        commands.try_recv().unwrap(),
        Command::SubmitChat(..)
    ));
}

#[test]
fn character_sections_and_data_entry_revoke_old_workspace_actions() {
    use crate::desktop::characters_state::Choice;
    let (mut s, _rx) = State::fixture_with_command_channel();
    s.connection = Connection::Connected("fixture".into());
    s.settings = Some(crate::desktop::settings_state::fixture());
    s.api_ui.observe(crate::desktop::api_state::fixture());
    s.characters_ui
        .profile_fixture()
        .load(s.api_ui.catalog.as_ref().unwrap());
    s.navigate(Page::Settings);
    s.select_settings_tab(Tab::Section(SettingsArea::Characters));
    s.set_settings_section_open("characters-provider", true);
    s.character_menu_toggle(s.character_surface_epoch(), Choice::Common);
    let old = s.character_surface_epoch();
    s.set_settings_section_open("characters-provider", false);
    s.set_settings_section_open("characters-provider", true);
    s.character_menu_toggle(old, Choice::Common);
    assert!(s.character_profile_read().menu().is_none());
    s.set_settings_section_open("characters-history", true);
    let entry = s.character_data_entry_epoch();
    assert!(s.character_data_entry_current(entry));
    s.set_settings_section_open("characters-history", false);
    s.set_settings_section_open("characters-history", true);
    assert!(!s.character_data_entry_current(entry));
    let current = s.character_data_entry_epoch();
    assert!(s.character_data_entry_current(current));
    let background = s.character_surface_epoch();
    s.character_history(0, true);
    assert!(!s.character_workspace_current(background));
    assert!(!s.character_data_entry_current(current));
}

#[test]
fn api_typed_sections_reject_wrong_and_retired_bindings() {
    use crate::desktop::api_state::{ApiSection, ReserveIntent};
    let mut s = State::fixture();
    s.api_ui.observe(crate::desktop::api_state::fixture());
    s.navigate(Page::Settings);
    s.select_settings_tab(Tab::Section(SettingsArea::Api));
    s.set_settings_section_open("api-reserve-keys", true);
    s.set_settings_section_open("api-fallbacks", true);
    let old = s.api_section_binding(ApiSection::Reserve);
    let wrong = s.api_section_binding(ApiSection::Fallback);
    let before = s.api_resilience_read().keys().len();
    s.api_reserve_intent(wrong, ReserveIntent::Add);
    assert_eq!(s.api_resilience_read().keys().len(), before);
    s.set_settings_section_open("api-reserve-keys", false);
    s.set_settings_section_open("api-reserve-keys", true);
    s.api_reserve_intent(old, ReserveIntent::Add);
    assert_eq!(s.api_resilience_read().keys().len(), before);
    s.api_reserve_intent(
        s.api_section_binding(ApiSection::Reserve),
        ReserveIntent::Add,
    );
    assert_eq!(s.api_resilience_read().keys().len(), before + 1);
}

#[test]
fn hub_stop_projection_and_intent_share_exact_worker_generation() {
    use super::super::model_catalog::{CatalogObservation, Receipt};
    use crate::desktop_common::contracts::WorkerBrowserCommand;
    use neuromita::settings::InstalledWorkerReference;
    let (mut state, mut commands) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    state.hub = super::super::hub_fixture::fixture();
    state
        .hub
        .fixture_catalog_mut()
        .fixture_observation(CatalogObservation::Ready);
    let package = state
        .hub
        .fixture_catalog_mut()
        .fixture_packages_mut()
        .iter_mut()
        .find(|p| p.key.package_id == "f5-tts")
        .unwrap();
    let key = package.key.clone();
    let reference = InstalledWorkerReference {
        model_id: package.models[0].id.clone(),
        package_id: key.package_id.clone(),
    };
    package.models[0].receipts.push(Receipt {
        reference: reference.clone(),
        service: AiService::Tts,
        selectable: true,
        selected: true,
        ready: true,
        rvc_available: false,
        rvc_required: false,
        rvc_enabled: false,
    });
    state.navigate(Page::AiHub);
    assert!(matches!(
        commands.try_recv().unwrap(),
        Command::CheckWorkerUpdates(None)
    ));
    state.hub.select_package(key);
    let mut snapshot = RuntimeSnapshot::default();
    let first = uuid::Uuid::new_v4();
    snapshot.services.insert(
        AiService::Tts,
        ServiceRuntimeStatus {
            phase: RuntimePhase::ModelReady,
            generation: Some(first),
            active_model: Some(LoadedModel {
                plugin_id: reference.model_id.clone(),
                asset_revision: Some(reference.package_id.clone()),
            }),
            ..Default::default()
        },
    );
    assert!(state.main_observes_update(&Update::RuntimeStatus(snapshot.clone())));
    state.apply(Update::RuntimeStatus(snapshot.clone()));
    let old = state
        .hub_stop_bindings()
        .into_iter()
        .find(|b| b.target.generation == first)
        .unwrap();
    snapshot.services.insert(
        AiService::Asr,
        ServiceRuntimeStatus {
            phase: RuntimePhase::ModelReady,
            generation: Some(uuid::Uuid::new_v4()),
            active_model: Some(LoadedModel {
                plugin_id: "foreign".into(),
                asset_revision: Some("foreign".into()),
            }),
            ..Default::default()
        },
    );
    assert!(!state.main_observes_update(&Update::RuntimeStatus(snapshot.clone())));
    state.apply(Update::RuntimeStatus(snapshot.clone()));
    let second = uuid::Uuid::new_v4();
    snapshot
        .services
        .get_mut(&AiService::Tts)
        .unwrap()
        .generation = Some(second);
    assert!(state.main_observes_update(&Update::RuntimeStatus(snapshot.clone())));
    state.apply(Update::RuntimeStatus(snapshot));
    state.hub_stop_worker_at(&old);
    assert!(commands.try_recv().is_err());
    let current = state
        .hub_stop_bindings()
        .into_iter()
        .find(|b| b.target.generation == second)
        .unwrap();
    state.hub_stop_worker_at(&current);
    assert!(
        matches!(commands.try_recv().unwrap(), Command::HubWorkerAt(_, HubWorkerAction::Browse(WorkerBrowserCommand::StopService(AiService::Tts, model, generation))) if model == reference && generation == second)
    );
}

#[test]
fn sandbox_microphone_rejects_replayed_action_and_foreign_receipt() {
    let (mut state, mut commands) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    let mut settings = super::super::settings_state::fixture();
    Arc::make_mut(&mut settings).values.speech.asr.enabled = true;
    state.settings = Some(settings);
    state.selection = Some(ChatSelection {
        character: neuromita::character::CharacterId::Crazy,
        revision: 1,
    });
    state.chat.fixture_observe_selection();
    state.navigate(Page::Sandbox);
    let old = state.chat_microphone_read().binding.unwrap();
    state.apply(Update::SpeechSessionStatus(
        neuromita::audio::controller::SpeechSessionObservation {
            snapshot: SpeechSessionSnapshot {
                phase: SpeechSessionPhase::Listening,
                ..Default::default()
            },
            ..Default::default()
        },
    ));
    assert!(!state.chat_microphone_intent(Some(old)));
    state.apply(Update::SpeechSessionStatus(
        neuromita::audio::controller::SpeechSessionObservation {
            snapshot: SpeechSessionSnapshot::default(),
            ..Default::default()
        },
    ));
    assert!(!state.chat_microphone_intent(Some(old)));
    assert!(commands.try_recv().is_err());
    let current = state.chat_microphone_read().binding.unwrap();
    assert!(state.chat_microphone_intent(Some(current)));
    let Command::ChatSpeechToggle(ticket, origin, session, true) = commands.try_recv().unwrap()
    else {
        panic!("start intent")
    };
    assert_eq!(session.phase, SpeechSessionPhase::Stopped);
    assert!(state.chat_microphone_read().binding.is_none());
    assert!(!state.apply(Update::ChatSpeechReceipt(
        uuid::Uuid::new_v4(),
        origin,
        Ok(())
    )));
    assert!(state.chat_microphone_read().binding.is_none());
    state.apply(Update::SpeechSessionStatus(
        neuromita::audio::controller::SpeechSessionObservation {
            snapshot: SpeechSessionSnapshot {
                phase: SpeechSessionPhase::Listening,
                ..Default::default()
            },
            ..Default::default()
        },
    ));
    assert!(state.apply(Update::ChatSpeechReceipt(ticket, origin, Ok(()))));
    let retired_stop = state.chat_microphone_read().binding.unwrap();
    let replacement = neuromita::audio::controller::SpeechSessionObservation {
        generation: uuid::Uuid::new_v4(),
        snapshot: SpeechSessionSnapshot {
            phase: SpeechSessionPhase::Listening,
            ..Default::default()
        },
        ..Default::default()
    };
    assert!(state.main_observes_update(&Update::SpeechSessionStatus(replacement.clone())));
    state.apply(Update::SpeechSessionStatus(replacement.clone()));
    assert!(!state.chat_microphone_intent(Some(retired_stop)));
    let stop = state.chat_microphone_read().binding.unwrap();
    assert!(state.chat_microphone_intent(Some(stop)));
    assert!(
        matches!(commands.try_recv().unwrap(), Command::ChatSpeechToggle(next, _, session, false) if next != ticket && session == replacement.stamp())
    );
    assert!(!state.apply(Update::ChatSpeechReceipt(
        ticket,
        origin,
        Err("late".into())
    )));
    assert!(state.chat_microphone_read().binding.is_none());
}
#[test]
fn speech_pilot_ime_preserves_local_draft_and_scope() {
    use super::super::features::speech::Number;
    use crate::desktop_common::contracts::{AdministrationSnapshot, SettingsMutation};
    let (state, mut commands) = numeric_scope_fixture();
    let field = Number::MinSpeech;
    let mut rt = runtime(state);
    assert!(rt.state.asr_number_enabled(field));
    while commands.try_recv().is_ok() {}
    rt.update(|_, tx| tx.scroll_into_view("settings-asr-min-speech"));
    settle(&mut rt);
    let (x, y) = rt.find("settings-asr-min-speech-value").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.016);
    assert_eq!(rt.presented_focus_key(), Some("input"));
    rt.key(rune::KeyEvent {
        key: rune::Key::Command('a'),
        mods: rune::Mods {
            cmd: true,
            ..Default::default()
        },
    });
    rt.frame(0.016);
    rt.ime(rune::Ime::Preedit("0.455".into(), Some((5, 5)), Vec::new()));
    rt.frame(0.016);
    assert!(rt.state.speech.number(field).preedit().is_some());
    let before = rt.state.speech.number(field).text.clone();
    let mut next = (**rt.state.settings.as_ref().unwrap()).clone();
    next.revision += 1;
    next.values.voice.volume =
        neuromita::settings::Volume::new(if next.values.voice.volume.get() == 21 {
            22
        } else {
            21
        })
        .unwrap();
    publish(
        &mut rt,
        Update::Administration(Box::new(AdministrationSnapshot {
            settings: Arc::new(next),
            presets: neuromita::presentation::PresetsView {
                assignments: Default::default(),
                revision: 1,
                records: vec![],
                providers: vec![],
                parameters: vec![],
            },
            prompt_sets: vec![],
        })),
    );
    assert_eq!(rt.state.speech.number(field).text, before);
    assert!(rt.state.speech.number(field).preedit().is_some());
    rt.ime(rune::Ime::Commit("0.455".into()));
    rt.frame(0.016);
    assert_eq!(rt.state.speech.number(field).text, "0.455");
    assert!(rt.state.speech.number(field).preedit().is_none());
    assert!(
        commands.try_recv().is_err(),
        "IME must not persist a local draft"
    );
    rt.window_focus(false);
    rt.frame(0.016);
    assert!(
        commands.try_recv().is_err(),
        "focus loss must not persist a local draft"
    );
    rt.window_focus(true);
    rt.frame(0.016);
    let old = rt.state.navigation_epoch();
    rt.update(|s, _| s.navigate(Page::Home));
    settle(&mut rt);
    rt.ime(rune::Ime::Commit("unexpected".into()));
    rt.frame(0.016);
    tab(&mut rt, Tab::Section(SettingsArea::Asr));
    assert_eq!(rt.state.speech.number(field).text, "0.455");
    assert!(rt.state.asr_number_edit(old, field).is_none());
    rt.update(|s, _| s.apply_asr_numbers_at(s.navigation_epoch()));
    rt.frame(0.016);
    assert!(
        matches!(commands.try_recv().unwrap(), Command::SettingsEdit(_, SettingsMutation::Asr(candidate, None)) if candidate.min_speech_ms == 455)
    );
    assert!(commands.try_recv().is_err());
}

#[test]
fn speech_pilot_voice_slider_rejects_replaced_drag() {
    use crate::desktop_common::contracts::{AdministrationSnapshot, SettingsMutation};
    for dpi in [1.0, 1.25] {
        let (mut state, mut commands) = State::fixture_with_command_channel();
        let mut settings = super::super::settings_state::fixture();
        Arc::make_mut(&mut settings).values.voice.volume =
            neuromita::settings::Volume::new(30).unwrap();
        state.settings = Some(settings);
        state.connection = Connection::Connected("voice-drag-fixture".into());
        state.navigate(Page::Settings);
        state.select_settings_tab(Tab::Section(SettingsArea::Voice));
        let mut rt = runtime(state);
        rt.set_viewport((1440.0, 900.0), dpi);
        rt.update(|_, tx| tx.scroll_into_view("settings-volume"));
        settle(&mut rt);
        while commands.try_recv().is_ok() {}
        let old = rt.state.voice_scope();
        assert!(old.is_some());
        let r = rt.presented("settings-volume").unwrap().0;
        let y = r[1] + r[3] * 0.5;
        let x = r[0] + r[2] * 0.7;
        rt.pointer_down(x, y);
        rt.frame(0.016);
        rt.pointer_move(r[0] + r[2] * 0.8, y);
        rt.frame(0.016);
        let draft = rt.state.voice_volume_draft();
        assert!(draft.is_some_and(|v| v > 50));
        assert!(commands.try_recv().is_err());
        let mut next = (**rt.state.settings.as_ref().unwrap()).clone();
        next.revision += 1;
        next.values.speech.asr.enabled = !next.values.speech.asr.enabled;
        publish(
            &mut rt,
            Update::Administration(Box::new(AdministrationSnapshot {
                settings: Arc::new(next),
                presets: neuromita::presentation::PresetsView {
                    assignments: Default::default(),
                    revision: 1,
                    records: vec![],
                    providers: vec![],
                    parameters: vec![],
                },
                prompt_sets: vec![],
            })),
        );
        assert_eq!(rt.state.voice_scope(), old);
        assert_eq!(rt.state.voice_volume_draft(), draft);
        rt.pointer_move(r[0] + r[2] * 0.85, y);
        rt.frame(0.016);
        assert!(rt.state.voice_volume_draft() > draft);
        assert!(commands.try_recv().is_err());
        let mut next = (**rt.state.settings.as_ref().unwrap()).clone();
        next.revision += 1;
        next.values.voice.volume = neuromita::settings::Volume::new(12).unwrap();
        publish(
            &mut rt,
            Update::Administration(Box::new(AdministrationSnapshot {
                settings: Arc::new(next),
                presets: neuromita::presentation::PresetsView {
                    assignments: Default::default(),
                    revision: 1,
                    records: vec![],
                    providers: vec![],
                    parameters: vec![],
                },
                prompt_sets: vec![],
            })),
        );
        assert_ne!(rt.state.voice_scope(), old);
        assert_eq!(rt.state.voice_volume_draft(), None);
        rt.pointer_move(r[0] + r[2] * 0.9, y);
        rt.frame(0.016);
        rt.pointer_up(r[0] + r[2] * 0.9, y);
        rt.frame(0.016);
        assert!(
            commands.try_recv().is_err(),
            "retired drag must not persist into replacement publication"
        );
        assert_eq!(rt.state.voice_volume_draft(), None);
        assert_eq!(
            rt.state
                .settings
                .as_ref()
                .unwrap()
                .values
                .voice
                .volume
                .get(),
            12
        );
        settle(&mut rt);
        assert_eq!(
            rt.presented("settings-volume").unwrap().0,
            r,
            "scope replacement must preserve geometry at DPI {dpi}"
        );
        let x = r[0] + r[2] * 0.65;
        let y = r[1] + r[3] * 0.5;
        rt.pointer_down(x, y);
        rt.frame(0.016);
        rt.pointer_up(x, y);
        rt.frame(0.016);
        assert!(
            matches!(commands.try_recv().unwrap(), Command::SettingsEdit(_, SettingsMutation::Volume(v)) if v > 50 && v < 80)
        );
        assert!(commands.try_recv().is_err());
        println!(
            "voice slider DPI={dpi}: old gesture retired, unrelated observation preserved drag, fresh gesture accepted, geometry exact"
        );
    }
}

#[test]
fn rune_startup_update_single_flight_and_home_indicator() {
    use neuromita::updater::check::NativeUpdateResult as U;
    let (mut state, mut rx) = State::fixture_with_command_channel();
    state.config = Some(LiveConfig {
        data: std::env::temp_dir(),
        launcher: neuromita::launcher::LauncherConfig::new(std::env::temp_dir()),
        model: None,
    });
    let mut rt = runtime(state);
    rt.update_if(|s, tx| s.poll_startup_update(tx));
    assert!(
        rx.try_recv().is_err(),
        "disconnected startup must not check"
    );
    publish(&mut rt, Update::Connected("fixture".into()));
    rt.update_if(|s, tx| {
        s.preview = true;
        s.poll_startup_update(tx)
    });
    assert!(rx.try_recv().is_err(), "preview must not check");
    rt.state.preview = false;
    rt.state.onboarding.requires_consent = true;
    rt.update_if(|s, tx| s.poll_startup_update(tx));
    assert!(rx.try_recv().is_err(), "consent must precede check");
    rt.state.onboarding.requires_consent = false;
    let sender = rt.state.runtime.as_ref().unwrap().commands.clone();
    for _ in 0..sender.capacity() {
        sender
            .try_send(Command::CheckNativeUpdate(uuid::Uuid::new_v4()))
            .unwrap();
    }
    rt.update_if(|s, tx| s.poll_startup_update(tx));
    assert!(rt.state.update_ui.startup_due());
    assert!(!rt.state.update_ui.busy());
    while rx.try_recv().is_ok() {}
    rt.update_if(|s, tx| s.poll_startup_update(tx));
    let Command::CheckNativeUpdate(ticket) = rx.try_recv().unwrap() else {
        panic!("expected one automatic check")
    };
    assert!(!rt.state.update_ui.startup_due());
    rt.update_if(|s, tx| s.poll_startup_update(tx));
    assert!(rx.try_recv().is_err());
    let before = rt.stats.rebuilds;
    let result = U::Available {
        tag: "v9.0.0".into(),
        asset_name: "fixture.zip".into(),
    };
    publish(
        &mut rt,
        Update::NativeUpdateChecked(uuid::Uuid::new_v4(), Ok(result.clone())),
    );
    assert_eq!(rt.stats.rebuilds, before);
    publish(&mut rt, Update::NativeUpdateChecked(ticket, Ok(result)));
    settle(&mut rt);
    assert!(rt.find("home-update-available").is_some());
    assert!(contains(&rt, "v9.0.0"));
    assert!(
        rx.try_recv().is_err(),
        "availability must not download/install"
    );
    let (x, y) = rt.find("home-update-available").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    assert_eq!(
        rt.state.mount().settings(),
        Some(Tab::Section(SettingsArea::Updates))
    );
    assert!(rx.try_recv().is_err());
    publish(&mut rt, Update::Connecting);
    publish(&mut rt, Update::Connected("fixture".into()));
    rt.update_if(|s, tx| s.poll_startup_update(tx));
    assert!(
        rx.try_recv().is_err(),
        "reconnect must not repeat startup check"
    );
    rt.update(|s, _| s.check_update());
    let Command::CheckNativeUpdate(manual) = rx.try_recv().unwrap() else {
        panic!("expected manual check")
    };
    assert_ne!(manual, ticket);
    publish(
        &mut rt,
        Update::NativeUpdateChecked(manual, Ok(U::NotPublished)),
    );
    rt.update(|s, _| s.navigate(Page::Home));
    settle(&mut rt);
    assert!(rt.find("home-update-available").is_none());
}

#[test]
fn global_maintenance_buttons_only_request_preview_and_retire_late_answers() {
    use crate::desktop_common::contracts::GlobalIntent;
    use neuromita::timeline::GlobalAction;
    let (mut state, mut rx) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    state.selection = Some(ChatSelection {
        character: neuromita::character::CharacterId::Crazy,
        revision: 1,
    });
    let origin = state.origin().unwrap();
    state
        .observe_conversation(
            origin,
            super::sandbox_reactivity::snapshot(1, 0, vec![], vec![]),
        )
        .unwrap();
    let mut rt = runtime(state);
    tab(&mut rt, Tab::Section(SettingsArea::Characters));
    for (key, action) in [
        ("global-reset", GlobalAction::ResetHistories),
        ("global-purge", GlobalAction::PurgeDeleted),
    ] {
        rt.update(|s, _| s.set_settings_section_open("characters-danger", true));
        settle(&mut rt);
        rt.update_if(|_, tx| {
            tx.scroll_into_view(key);
            true
        });
        settle(&mut rt);
        let (x, y) = rt.find(key).expect("global action");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        settle(&mut rt);
        let ticket = std::iter::from_fn(|| rx.try_recv().ok())
            .find_map(|command| match command {
                Command::GlobalMaintenance(ticket, GlobalIntent::Preview(actual)) => {
                    assert_eq!(action, actual);
                    Some(ticket)
                }
                Command::GlobalMaintenance(_, GlobalIntent::Confirm(_)) => {
                    panic!("missing consent")
                }
                _ => None,
            })
            .expect("preview dispatched");
        assert!(rt.find("global-apply").is_none());
        assert!(rt.find("global-dialog-content").is_some());
        assert_eq!(
            rt.find(key),
            Some((x, y)),
            "opening a dialog must not move the trigger"
        );
        if key == "global-purge" {
            let mut locked = super::sandbox_reactivity::snapshot(2, 0, vec![], vec![]);
            locked.read_only = true;
            rt.update_if(move |s, tx| s.apply_rendered(Update::Snapshot(origin, locked), tx));
            settle(&mut rt);
            assert!(rt.find("global-dialog-content").is_none());
            assert!(rt.state.game_history_read_only());
            let (x, y) = rt.find(key).unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            settle(&mut rt);
            assert!(
                !std::iter::from_fn(|| rx.try_recv().ok())
                    .any(|c| matches!(c, Command::GlobalMaintenance(..)))
            );
            assert!(
                !rt.state
                    .apply(Update::GlobalMaintenance(ticket, Err("revoked".into())))
            );
        }
        rt.update(|s, _| s.set_settings_section_open("characters-danger", false));
        settle(&mut rt);
        assert!(
            !rt.state
                .apply(Update::GlobalMaintenance(ticket, Err("retired".into())))
        );
    }
}

#[test]
fn rune_transition_telegram_never_connects_or_overwrites_fields() {
    use neuromita::preset_transfer::python_providers::TelegramCredentials;
    let (state, mut rx) = State::fixture_with_command_channel();
    let mut rt = runtime(state);
    let event = |phone: &str| {
        Update::TransitionTelegram(Some(TelegramCredentials {
            api_id: "17".into(),
            api_hash: "fixture-hash".into(),
            phone: phone.into(),
        }))
    };
    publish(&mut rt, event("first"));
    publish(&mut rt, event("second"));
    let tg = &rt.state.telegram_ui;
    let fields = tg.connect_intent(tg.epoch()).unwrap();
    assert!(fields.phone == "first" && fields.api_id == "17" && fields.api_hash == "fixture-hash");
    assert!(rx.try_recv().is_err());
}
