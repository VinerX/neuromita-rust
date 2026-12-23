//! Opt-in GameLink test. Only the dialogue provider is simulated.
//! NEUROMITA_TEST_SEMANTIC_ROOT points to a QA data root with settings.json
//! and AIData/WorkerPackages/semantic. Never open its databases or presets.
use super::*;
use neuromita::{
    knowledge::history_selection::{Decision, Selection},
    settings::{AppSettings, HistoryGenerationMode, SettingsSource},
};
use std::path::Path;
use std::time::{Duration, Instant};

fn copy_package(source: &Path, destination: &Path) {
    std::fs::create_dir_all(destination).unwrap();
    for entry in std::fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let kind = entry.file_type().unwrap();
        let target = destination.join(entry.file_name());
        if kind.is_dir() {
            copy_package(&entry.path(), &target);
        } else {
            assert!(kind.is_file());
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

async fn start_native(db: &Database) -> Game {
    start_native_with_prompts(db, None).await
}

async fn start_native_with_prompts(
    db: &Database,
    prompts: Option<Arc<neuromita::prompts::PromptCatalog>>,
) -> Game {
    start_profile(db, native_profile(db), prompts).await
}

fn native_profile(db: &Database) -> AppSettings {
    let source = PathBuf::from(std::env::var_os("NEUROMITA_TEST_SEMANTIC_ROOT").unwrap());
    let package = "AIData/WorkerPackages/semantic";
    copy_package(&source.join(package), &db.0.join(package));
    let data: Value =
        serde_json::from_slice(&std::fs::read(source.join("settings.json")).unwrap()).unwrap();
    let mut profile = AppSettings::initial_profile();
    profile.native_workers = serde_json::from_value(json!({
        "semantic": data["settings"]["native_workers"]["semantic"]
    }))
    .unwrap();
    profile.native_knowledge =
        serde_json::from_value(data["settings"]["native_knowledge"].clone()).unwrap();
    let selection = profile.native_knowledge.0.as_ref().unwrap();
    assert_eq!(
        selection.embedding.model_id,
        "intfloat/multilingual-e5-base"
    );
    assert_eq!(
        selection.reranker.as_ref().unwrap().model.model_id,
        "qwen3_reranker_0_6b"
    );
    profile
}

async fn start_profile(
    db: &Database,
    profile: AppSettings,
    prompts: Option<Arc<neuromita::prompts::PromptCatalog>>,
) -> Game {
    let (sent, calls) = mpsc::unbounded_channel();
    let mut cfg = config(sent).with_ai_hub_install_root(db.0.clone());
    cfg.prompts = prompts;
    cfg.settings.source = SettingsSource::initial(profile);
    cfg.game_link = Some(GameLinkConfig::new("127.0.0.1:0".parse().unwrap()));
    cfg.timeline = TimelineConfig::Persistent {
        database: db.path(),
    };
    Game::connect(ApplicationLifecycle::start(cfg).await.unwrap(), calls).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires isolated E5 and Qwen3 packages in NEUROMITA_TEST_SEMANTIC_ROOT"]
async fn native_sandbox_graph_requires_live_topic_across_reselection_and_restart() {
    use neuromita::{
        api::CharacterApi,
        character::CharacterId,
        memory::{MemoryCommand, MemoryPriority, MemoryRelation},
        settings::HistoryQueryTail,
    };
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    for pass in 0..2 {
        let mut game = start_native(&db).await;
        let actor = CharacterId::Kind;
        if pass == 0 {
            let owner = CharacterApi::get(actor).unwrap();
            owner
                .edit_memories(
                    owner.memories().await.unwrap(),
                    vec![
                        MemoryCommand::Add {
                            priority: MemoryPriority::High,
                            content: "Синий камень спрятан в шкатулке".into(),
                        },
                        MemoryCommand::LinkEntities(MemoryRelation {
                            subject: "Сапфир".into(),
                            predicate: "лежит".into(),
                            object: "Ларец".into(),
                        }),
                    ],
                )
                .await
                .unwrap();
        }
        SettingsApi::edit::<HistoryGenerationSettings>(|s| {
            s.mode = HistoryGenerationMode::Fusion;
            s.active_messages = 32;
            s.query_tail = Some(HistoryQueryTail {
                messages: 0,
                ..Default::default()
            });
        })
        .unwrap();
        for (index, (text, expected)) in [
            ("А потом?", false),
            ("Где сапфир?", true),
            ("Расскажи подробнее", true),
            ("Дальше?", false),
            ("Напомни, где сапфир?", true),
        ]
        .into_iter()
        .enumerate()
        {
            if index == 3 {
                let current = game.app.timeline_selection();
                game.app
                    .select_timeline_branch(current.branch_id, current)
                    .unwrap();
            }
            let start = Instant::now();
            game.send(json!({
                "action":"create_task","req_id":Uuid::new_v4(),"type":"answer",
                "character":"Kind","sender":"Player","participants":["Kind"],
                "data":{"message":text},"context":{}
            }))
            .await;
            let pending = receive_unity(&mut game.read, "task_update", false).await;
            assert_eq!(pending["status"], "PENDING", "{pending}");
            let call = tokio::time::timeout(Duration::from_secs(120), game.calls.recv())
                .await
                .unwrap()
                .unwrap();
            let knowledge = call.context.prepared_knowledge.as_deref().unwrap_or("");
            let count = knowledge.matches("Сапфир -> лежит -> Ларец").count();
            eprintln!(
                "native graph pass={pass} turn={index} links={count} elapsed_ms={}",
                start.elapsed().as_millis()
            );
            assert_eq!(count, usize::from(expected), "{pass} {index}: {knowledge}");
            if index == 1 {
                assert!(knowledge.contains("Синий камень"), "{knowledge}");
            }
            call.reply.send("Хорошо.".into()).unwrap();
            let done = receive_unity(&mut game.read, "task_update", true).await;
            assert_eq!(done["uid"], pending["uid"]);
            assert_eq!(done["status"], "SUCCESS");
        }
        game.stop().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires isolated E5 and Qwen3 packages in NEUROMITA_TEST_SEMANTIC_ROOT"]
async fn native_pair_ready_on_repeated_startup() {
    use neuromita::ai_runtime::{AiService, runtime_status::RuntimePhase};
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let profile = native_profile(&db);
    for pass in 0..3 {
        let start = Instant::now();
        let game = start_profile(&db, profile.clone(), None).await;
        let connected = start.elapsed().as_millis();
        let runtime = &game.app.presenter().ai_runtime;
        let mut observation = runtime.observe();
        tokio::time::timeout(Duration::from_secs(120), async {
            loop {
                let snapshot = runtime.snapshot();
                let phases =
                    [AiService::Embedding, AiService::Reranker].map(|s| snapshot.service(s).phase);
                assert!(!phases.contains(&RuntimePhase::Failed));
                if phases == [RuntimePhase::ModelReady; 2] {
                    break;
                }
                observation.changed().await;
            }
        })
        .await
        .expect("semantic workers did not become ready");
        eprintln!(
            "native startup pass={pass} connected_ms={connected} ready_ms={}",
            start.elapsed().as_millis()
        );
        game.stop().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires isolated E5 and Qwen3 packages in NEUROMITA_TEST_SEMANTIC_ROOT"]
async fn native_partial_start_releases_sibling_and_recovers_in_place() {
    use neuromita::ai_runtime::{AiService, runtime_status::RuntimePhase};
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut profile = native_profile(&db);
    let valid = profile.native_knowledge.0.clone().unwrap();
    let mut broken = valid.clone();
    broken.reranker.as_mut().unwrap().model.model_id = "missing_reranker".into();
    profile.native_knowledge.0 = Some(broken.clone());
    let game = start_profile(&db, profile, None).await;
    let presenter = game.app.presenter();
    let services = [AiService::Embedding, AiService::Reranker];
    tokio::time::timeout(Duration::from_secs(120), async {
        let mut observation = presenter.ai_runtime.observe();
        loop {
            let status = presenter.ai_runtime.snapshot();
            if services
                .iter()
                .all(|&s| status.service(s).phase == RuntimePhase::Failed)
            {
                let reason = status.service(AiService::Reranker).last_error.unwrap();
                assert!(reason.contains("not installed"), "{reason}");
                break;
            }
            observation.changed().await;
        }
    })
    .await
    .expect("partial startup did not report failure");
    presenter
        .settings
        .apply_native_knowledge(
            presenter.native_hub.as_ref().unwrap(),
            Some(broken),
            Some(valid),
        )
        .await
        .unwrap();
    let status = presenter.ai_runtime.refresh_status().await;
    for service in services {
        assert_eq!(status.service(service).phase, RuntimePhase::ModelReady);
    }
    game.stop().await;
}

async fn private_call(game: &mut Game, request: &Value) -> (Value, LlmCall) {
    game.send(request.clone()).await;
    let pending = receive_unity(&mut game.read, "task_update", false).await;
    assert_eq!(pending["status"], "PENDING");
    let call = tokio::time::timeout(Duration::from_secs(120), async {
        tokio::select! {
            call = game.calls.recv() => call.expect("dialogue provider stopped"),
            line = async {
                let mut line = String::new();
                loop {
                    line.clear();
                    assert!(game.read.read_line(&mut line).await.unwrap() > 0);
                    let frame: Value = serde_json::from_str(&line).unwrap();
                    if frame["type"] == "task_update" && frame["uid"] == pending["uid"]
                        && frame["status"] != "PENDING" {
                        break frame["status"].clone();
                    }
                }
            } => panic!("task ended before provider admission: {line}"),
        }
    })
    .await
    .expect("native retrieval timeout");
    (pending, call)
}

fn graph_catalog(db: &Database, with_fact: bool) -> Arc<neuromita::prompts::PromptCatalog> {
    let root = db.0.join("GraphPrompts");
    let set = root.join("Kind/Default");
    std::fs::create_dir_all(set.join("Main")).unwrap();
    std::fs::write(set.join("main_template.txt"), "[<Main/init.script>]\n").unwrap();
    let mut script = String::new();
    if with_fact {
        script.push_str("SEED_MEMORY High | Камни хранятся в разных местах\n");
    }
    script.push_str(concat!(
        "LINK_ENTITIES Сапфир -> лежит -> Ларец\n",
        "LINK_ENTITIES Янтарь -> лежит -> Сундук\n",
        "RETURN \"hello\"\n",
    ));
    std::fs::write(set.join("Main/init.script"), script).unwrap();
    Arc::new(neuromita::prompts::PromptCatalog::new(root))
}

async fn check_private_graph(mut game: Game, mode: HistoryGenerationMode) {
    let (a, b) = game.pair().await;
    SettingsApi::edit::<HistoryGenerationSettings>(|s| {
        s.mode = mode;
        s.active_messages = 32;
        s.query_tail = Some(neuromita::settings::HistoryQueryTail {
            messages: 0,
            ..Default::default()
        });
        s.continuity.enabled = true;
    })
    .unwrap();
    for step in 0..3 {
        for (actor, stone, other) in [(&a, "Сапфир", "Янтарь"), (&b, "Янтарь", "Сапфир")]
        {
            let question = [stone, "А дальше?", "Поговорим про погоду"][step];
            let request = player(actor, 0, question);
            let start = Instant::now();
            let (pending, call) = private_call(&mut game, &request).await;
            let input = &call.context;
            let evidence = input.prepared_knowledge.as_deref().unwrap_or_default();
            assert_eq!(
                evidence.matches(&format!("{stone} -> лежит ->")).count(),
                usize::from(step != 2),
                "{step} {stone}: {evidence}"
            );
            assert!(!evidence.contains(&format!("{other} -> лежит ->")));
            let summary = game
                .app
                .presenter()
                .chat
                .latest_diagnostic_view(input.character_id)
                .unwrap()
                .context
                .unwrap();
            assert_eq!(summary.owner, Some(input.actor_key()));
            let trace = summary.history_selection.unwrap();
            assert_eq!(trace.native_vectors, mode == HistoryGenerationMode::Fusion);
            eprintln!(
                "private graph step={step} elapsed_ms={} timing={:?}",
                start.elapsed().as_millis(),
                trace.timing
            );
            game.finish_turn(&request, &pending["uid"], call, "Хорошо")
                .await;
        }
    }
    game.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_graph_follows_the_addressed_owner() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let (sent, calls) = mpsc::unbounded_channel();
    let mut cfg = config(sent);
    cfg.prompts = Some(graph_catalog(&db, false));
    cfg.game_link = Some(GameLinkConfig::new("127.0.0.1:0".parse().unwrap()));
    cfg.timeline = TimelineConfig::Persistent {
        database: db.path(),
    };
    let game = Game::connect(ApplicationLifecycle::start(cfg).await.unwrap(), calls).await;
    check_private_graph(game, HistoryGenerationMode::Keyword).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires isolated E5 and Qwen3 packages in NEUROMITA_TEST_SEMANTIC_ROOT"]
async fn native_private_graph_follows_the_addressed_owner() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let game = start_native_with_prompts(&db, Some(graph_catalog(&db, true))).await;
    check_private_graph(game, HistoryGenerationMode::Fusion).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires isolated E5 and Qwen3 packages in NEUROMITA_TEST_SEMANTIC_ROOT"]
async fn native_private_rerank_matches_each_actor_prompt() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = start_native(&db).await;
    let (a, b) = game.pair().await;
    let actors = [(&a, "КварцА", "КварцБ"), (&b, "КварцБ", "КварцА")];
    policy(HistoryGenerationMode::Off);
    for (actor, own, _) in actors {
        let request = player(actor, 0, "Где спрятан кварц?");
        let (task, call) = game.begin(&request).await;
        let mut response =
            neuromita::generation::StructuredResponse::spoken(format!("Кварц лежит в ящике {own}"));
        response.memory_add = Some(vec![format!("normal|Кварц в ящике {own}")]);
        call.reply.structured(response);
        let reply = receive_unity(&mut game.read, "task_update", true).await;
        assert_eq!(reply["uid"], task);
        assert_eq!(reply["status"], "SUCCESS");
        assert_eq!(game.poll_exact(&task, "SUCCESS").await, reply["body"]);
    }
    let current = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
    SettingsApi::replace(
        current.revision,
        HistoryGenerationSettings {
            mode: HistoryGenerationMode::Fusion,
            max_results: 2,
            active_messages: 1,
            ..current.value
        },
    )
    .unwrap();
    let mut owners = std::collections::BTreeSet::new();
    for (actor, own, foreign) in actors {
        let request = player(actor, 0, "Напомни, в каком ящике лежит кварц?");
        let start = Instant::now();
        let (pending, call) = private_call(&mut game, &request).await;
        let input = &call.context;
        let summary = game
            .app
            .presenter()
            .chat
            .latest_diagnostic_view(input.character_id)
            .unwrap()
            .context
            .unwrap();
        assert_eq!(summary.owner, Some(input.actor_key()));
        assert!(owners.insert(input.actor_key()));
        assert_eq!(summary.branch_id, input.view.branch.0);
        let trace = summary.history_selection.unwrap();
        assert_eq!(trace.outcome, Selection::Selected);
        assert!(trace.native_vectors);
        let t = &trace.timing;
        let stages = t.model_wait_us.unwrap_or_default()
            + t.query_us.unwrap()
            + t.documents_us.unwrap()
            + t.rerank_us.unwrap();
        assert!(stages <= t.total_us.unwrap());
        eprintln!("native timing {t:?}");
        assert_eq!(trace.limit, 2);
        assert_eq!(trace.reranked, 3);
        assert_eq!(trace.candidates.len(), 3);
        assert_eq!(trace.candidates[2].decision, Decision::Limit);
        assert!(
            trace.candidates[..2]
                .iter()
                .all(|row| row.decision == Decision::Included)
        );
        let prompt = input.prepared_knowledge.as_deref().unwrap();
        assert!(prompt.contains(own) && !prompt.contains(foreign));
        let messages = input.view.messages();
        let window = input.history_window.as_ref().unwrap();
        for row in &trace.candidates {
            if row.history {
                assert!(
                    messages
                        .iter()
                        .any(|m| m.event_id.0 == row.id && window.is_archived(m.event_id))
                );
            } else {
                assert!(
                    input
                        .memories
                        .iter()
                        .any(|m| m.id.0 == row.id && m.content.contains(own))
                );
            }
            assert_eq!(
                prompt.contains(&row.id.to_string()),
                row.decision == Decision::Included
            );
        }
        assert!(
            trace
                .candidates
                .iter()
                .any(|row| !row.history && row.decision == Decision::Included)
        );
        assert!(
            trace
                .candidates
                .iter()
                .any(|row| row.history && row.vector.is_some())
        );
        eprintln!(
            "native elapsed_ms={} reranked={} ranks={:?}",
            start.elapsed().as_millis(),
            trace.reranked,
            trace
                .candidates
                .iter()
                .map(|row| (row.initial_rank, row.final_score, row.decision))
                .collect::<Vec<_>>()
        );
        game.finish_turn(&request, &pending["uid"], call, "confirmed")
            .await;
    }
    game.stop().await;
}
