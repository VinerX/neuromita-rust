use super::*;

#[path = "native_private_history.rs"]
mod native_private_history;
use neuromita::settings::{HistoryGenerationMode, HistoryGenerationSettings, SettingsApi};

fn policy(mode: HistoryGenerationMode) {
    let previous = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
    SettingsApi::replace(
        previous.revision,
        HistoryGenerationSettings {
            mode,
            active_messages: 1,
            ..previous.value
        },
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn followups_retain_only_the_addressed_kind_owners_archive() {
    use neuromita::knowledge::history_selection::Decision;
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start().await;
    let (a, b) = game.pair().await;
    let actors = [
        (&a, "AlphaPrivate", "BetaPrivate"),
        (&b, "BetaPrivate", "AlphaPrivate"),
    ];
    let previous = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
    let mut settings = previous.value;
    settings.active_messages = 1;
    settings.mode = HistoryGenerationMode::Keyword;
    settings.continuity.enabled = true;
    settings.query_tail = Some(neuromita::settings::HistoryQueryTail {
        messages: 0,
        ..Default::default()
    });
    SettingsApi::replace(previous.revision, settings).unwrap();
    for (question, expected) in [
        ("start", false),
        ("quartz", true),
        ("А дальше?", true),
        ("unrelated", false),
        ("А дальше?", false),
    ] {
        for (actor, own, foreign) in actors {
            let request = player(actor, 0, question);
            let (task, call) = game.begin(&request).await;
            let input = &call.context;
            let evidence = input.prepared_knowledge.as_deref().unwrap_or_default();
            assert!(!evidence.contains(foreign));
            assert_eq!(evidence.contains(own), expected, "{question}: {evidence}");
            let summary = game
                .app
                .presenter()
                .chat
                .latest_diagnostic_view(input.character_id)
                .unwrap()
                .context
                .unwrap();
            assert_eq!(summary.owner, Some(input.actor_key()));
            let identity = summary.hardcore.unwrap();
            assert_eq!(identity.actor_instance_id.text, actor["actor_id"]);
            assert!(!identity.actor_instance_id.truncated);
            assert_eq!(identity.epoch, 0);
            let trace = summary.history_selection.unwrap();
            for row in trace.candidates.iter().filter(|row| row.history) {
                assert_eq!(
                    row.decision == Decision::Included,
                    evidence.contains(&format!("event={} ", row.id))
                );
            }
            if question != "start" {
                let past = input
                    .view
                    .messages()
                    .into_iter()
                    .find(|m| m.content.contains(own))
                    .unwrap();
                assert_eq!(
                    trace.candidates.iter().any(|row| row.history
                        && row.id == past.event_id.0
                        && row.decision == Decision::Included),
                    expected
                );
                if expected {
                    assert!(
                        input
                            .history_window
                            .as_ref()
                            .unwrap()
                            .is_archived(past.event_id)
                    );
                }
            }
            let answer = if question == "start" {
                format!("quartz {own}")
            } else {
                "OK".into()
            };
            game.finish_turn(&request, &task, call, &answer).await;
        }
    }
    game.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn archived_evidence_stays_with_each_kind_owner() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start().await;
    let (a, b) = game.pair().await;
    let actors = [
        (&a, "AlphaPrivate", "BetaPrivate"),
        (&b, "BetaPrivate", "AlphaPrivate"),
    ];
    for (actor, own, _) in actors {
        let request = player(actor, 0, "remember quartz");
        let (task, call) = game.begin(&request).await;
        let payload = crate::local_gemini_payload(call.context.clone()).await;
        assert_eq!(payload.to_string().matches("[First Encounter]").count(), 1);
        game.finish_turn(&request, &task, call, &format!("quartz {own}"))
            .await;
    }
    for mode in [
        HistoryGenerationMode::Vector,
        HistoryGenerationMode::Fusion,
        HistoryGenerationMode::Keyword,
        HistoryGenerationMode::Fts,
    ] {
        policy(mode);
        for (actor, own, foreign) in actors {
            let request = player(
                actor,
                0,
                if mode == HistoryGenerationMode::Vector {
                    "quartzes"
                } else {
                    "quartz"
                },
            );
            let (task, call) = game.begin(&request).await;
            let input = &call.context;
            let window = input.history_window.as_ref().expect("private archive");
            let payload = crate::local_gemini_payload(input.clone()).await.to_string();
            assert!(!payload.contains("[First Encounter]"), "{mode:?}");
            assert!(
                payload.contains(own) && !payload.contains(foreign),
                "{mode:?}"
            );
            let evidence = input
                .prepared_knowledge
                .as_deref()
                .expect("private evidence");
            assert!(evidence.contains("[RETRIEVED TIMELINE EVIDENCE]"));
            assert!(
                evidence.contains(own) && !evidence.contains(foreign),
                "{evidence}"
            );
            let messages = input.view.messages();
            let past = messages.iter().find(|m| m.content.contains(own)).unwrap();
            assert!(window.is_archived(past.event_id));
            assert!(window.is_active(messages.last().unwrap().event_id));
            assert!(evidence.contains(&format!("event={} ", past.event_id.0)));
            knowledge(&call, &[own], &[foreign]);
            let summary = game
                .app
                .presenter()
                .chat
                .latest_diagnostic_view(input.character_id)
                .unwrap()
                .context
                .unwrap();
            assert_eq!(summary.branch_id, input.view.branch.0);
            assert_eq!(summary.owner, Some(input.actor_key()));
            let identity = summary.hardcore.unwrap();
            assert_eq!(identity.actor_instance_id.text, actor["actor_id"]);
            assert!(!identity.actor_instance_id.truncated);
            assert_eq!(identity.epoch, 0);
            let trace = summary.history_selection.unwrap();
            use neuromita::knowledge::history_selection::{Decision, Selection};
            assert_eq!(trace.mode, mode);
            assert_eq!(trace.outcome, Selection::Selected);
            assert_eq!(trace.archived, window.archived_count());
            assert!(trace.timing.total_us.is_some());
            assert!(trace.timing.model_wait_us.is_none());
            assert!(trace.timing.query_us.is_none() && trace.timing.documents_us.is_none());
            assert!(trace.timing.rerank_us.is_none());
            assert!(trace.candidates.iter().any(|row| row.history
                && row.id == past.event_id.0
                && row.decision == Decision::Included));
            for row in trace.candidates.iter().filter(|row| row.history) {
                assert!(
                    messages
                        .iter()
                        .any(|m| m.event_id.0 == row.id && window.is_archived(m.event_id))
                );
                assert_eq!(
                    row.decision == Decision::Included,
                    evidence.contains(&format!("event={} ", row.id))
                );
            }
            assert!(!serde_json::to_string(&trace).unwrap().contains(own));
            game.finish_turn(&request, &task, call, "confirmed").await;
        }
    }
    policy(HistoryGenerationMode::Fusion);
    for key in ["session_id", "expected_branch_id"] {
        let mut stale = b.clone();
        stale[key] = json!(uid());
        game.blocked(player(&stale, 0, "quartz")).await;
    }
    game.die(&b).await;
    game.blocked(player(&b, 0, "quartz")).await;
    let request = player(&b, 1, "quartz");
    let (task, call) = game.begin(&request).await;
    let summary = game
        .app
        .presenter()
        .chat
        .latest_diagnostic_view(call.context.character_id)
        .unwrap()
        .context
        .unwrap();
    let identity = summary.hardcore.unwrap();
    assert_eq!(identity.actor_instance_id.text, b["actor_id"]);
    assert_eq!(identity.epoch, 1);
    knowledge(&call, &["quartz"], &["AlphaPrivate", "BetaPrivate"]);
    assert!(call.context.history_window.is_none());
    assert!(call.context.prepared_knowledge.is_none());
    game.finish_turn(&request, &task, call, "confirmed").await;
    game.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_fact_is_available_without_an_archive_hit_and_never_crosses_owners() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start().await;
    let (a, b) = game.pair().await;
    let request = player(&a, 0, "remember this");
    let (task, call) = game.begin(&request).await;
    let mut response = neuromita::generation::StructuredResponse::spoken("confirmed");
    response.memory_add = Some(vec!["normal|quartz PrivateAmber".into()]);
    call.reply.structured(response);
    let reply = receive_unity(&mut game.read, "task_update", true).await;
    assert_eq!(reply["uid"], task);
    assert_eq!(reply["status"], "SUCCESS", "{reply}");
    assert_eq!(game.poll_exact(&task, "SUCCESS").await, reply["body"]);

    for mode in [
        HistoryGenerationMode::Keyword,
        HistoryGenerationMode::Fts,
        HistoryGenerationMode::Vector,
        HistoryGenerationMode::Fusion,
        HistoryGenerationMode::Off,
    ] {
        let previous = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
        SettingsApi::replace(
            previous.revision,
            HistoryGenerationSettings {
                mode,
                active_messages: if mode == HistoryGenerationMode::Keyword {
                    1
                } else {
                    64
                },
                ..previous.value
            },
        )
        .unwrap();
        for (actor, owns) in [(&b, false), (&a, true)] {
            let request = player(
                actor,
                0,
                if mode == HistoryGenerationMode::Off {
                    "quartz again"
                } else {
                    "quartz"
                },
            );
            let (task, call) = game.begin(&request).await;
            let input = &call.context;
            assert_eq!(
                input
                    .memories
                    .iter()
                    .any(|m| m.content.contains("PrivateAmber")),
                owns
            );
            assert!(input.history_window.is_none());
            assert_eq!(
                input
                    .prepared_knowledge
                    .as_deref()
                    .unwrap_or_default()
                    .contains("PrivateAmber"),
                owns,
                "{mode:?}"
            );
            if owns && mode != HistoryGenerationMode::Off {
                use neuromita::knowledge::history_selection::{Decision, Selection};
                let summary = game
                    .app
                    .presenter()
                    .chat
                    .latest_diagnostic_view(input.character_id)
                    .unwrap()
                    .context
                    .unwrap();
                let trace = summary.history_selection.unwrap();
                assert_eq!(trace.outcome, Selection::NoHistory);
                let fact = input
                    .memories
                    .iter()
                    .find(|m| m.content.contains("PrivateAmber"))
                    .unwrap();
                assert!(trace.candidates.iter().any(|row| !row.history
                    && row.id == fact.id.0
                    && row.decision == Decision::Included));
            }
            game.finish_turn(&request, &task, call, "confirmed").await;
        }
    }
    game.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_disabled_archive_does_not_restore_the_full_conversation() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start().await;
    let (a, b) = game.pair().await;
    game.accepted(&player(&a, 0, "OtherPrivateNeedle")).await;
    game.accepted(&player(&b, 0, "PrivateNeedle hidden text"))
        .await;
    for mode in [
        HistoryGenerationMode::KeywordFts,
        HistoryGenerationMode::Vector,
    ] {
        SettingsApi::edit::<HistoryGenerationSettings>(|s| {
            s.mode = mode;
            s.active_messages = 1;
            s.search_history = false;
        })
        .unwrap();
        let request = player(&b, 0, "PrivateNeedle");
        let (task, call) = game.begin(&request).await;
        let window = call
            .context
            .history_window
            .as_ref()
            .expect("retain active window");
        assert_eq!(window.archived_count(), 0);
        assert!(call.context.prepared_knowledge.is_none());
        let messages = call.context.view.messages();
        assert!(messages.iter().any(|m| m.content.contains("hidden text")));
        assert!(window.is_active(messages.last().unwrap().event_id));
        let payload = crate::local_gemini_payload(call.context.clone())
            .await
            .to_string();
        assert!(payload.contains("PrivateNeedle"));
        assert!(!payload.contains("hidden text") && !payload.contains("OtherPrivateNeedle"));
        game.finish_turn(&request, &task, call, "confirmed").await;
    }
    game.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_private_history_hit_keeps_the_complete_dialogue() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start().await;
    let (a, b) = game.pair().await;
    game.accepted(&player(&a, 0, "ForeignNeedle")).await;
    game.accepted(&player(&b, 0, "KeepPrivateHistory")).await;
    for mode in [
        HistoryGenerationMode::Keyword,
        HistoryGenerationMode::Fts,
        HistoryGenerationMode::Off,
        HistoryGenerationMode::Vector,
        HistoryGenerationMode::Fusion,
    ] {
        policy(mode);
        let query = match mode {
            HistoryGenerationMode::Vector => "zzzzzz",
            HistoryGenerationMode::Fusion => "yyyyyy",
            HistoryGenerationMode::Keyword => "ForeignNeedle",
            HistoryGenerationMode::Fts => "UnmatchedNeedle",
            _ => "KeepPrivateHistory",
        };
        let request = player(&b, 0, query);
        let (task, call) = game.begin(&request).await;
        assert!(call.context.history_window.is_none(), "{mode:?}");
        assert!(call.context.prepared_knowledge.is_none(), "{mode:?}");
        knowledge(&call, &["KeepPrivateHistory"], &[]);
        let summary = game
            .app
            .presenter()
            .chat
            .latest_diagnostic_view(call.context.character_id)
            .unwrap()
            .context
            .unwrap();
        if mode == HistoryGenerationMode::Off {
            assert!(summary.history_selection.is_none());
        } else {
            let trace = summary.history_selection.unwrap();
            assert_eq!(trace.mode, mode);
            assert!(trace.candidates.is_empty());
            assert_eq!(
                trace.outcome,
                neuromita::knowledge::history_selection::Selection::NoMatch
            );
        }
        game.finish_turn(&request, &task, call, "confirmed").await;
    }
    game.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fusion_promotes_a_dual_hit_without_contacting_the_configured_provider() {
    use neuromita::knowledge::{
        KnowledgeRetrieval,
        embedding::{
            Embedding, EmbeddingFuture, EmbeddingProvider, EmbeddingPurpose, EmbeddingSpace,
        },
        semantic_memory::SemanticMemoryRetriever,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct ExternalProvider {
        calls: AtomicUsize,
        space: EmbeddingSpace,
    }
    impl EmbeddingProvider for ExternalProvider {
        fn space(&self) -> &EmbeddingSpace {
            &self.space
        }
        fn embed(&self, _: EmbeddingPurpose, _: String) -> EmbeddingFuture<'_, Embedding> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Embedding::new(vec![1.0, 0.0], &self.space) })
        }
    }

    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let provider = Arc::new(ExternalProvider {
        calls: AtomicUsize::new(0),
        space: EmbeddingSpace::new("rust/cpu", "fixture", "local-transformers-v1", 2).unwrap(),
    });
    let (sent, calls) = mpsc::unbounded_channel();
    let mut cfg = config(sent);
    cfg.knowledge = KnowledgeRetrieval::semantic(Arc::new(
        SemanticMemoryRetriever::new(provider.clone(), 16).unwrap(),
    ));
    cfg.game_link = Some(GameLinkConfig::new("127.0.0.1:0".parse().unwrap()));
    cfg.timeline = TimelineConfig::Persistent {
        database: db.path(),
    };
    let mut game = Game::connect(ApplicationLifecycle::start(cfg).await.unwrap(), calls).await;
    let (a, b) = game.pair().await;
    for actor in [&a, &b] {
        let request = player(actor, 0, "астролябии");
        let (task, call) = game.begin(&request).await;
        game.finish_turn(
            &request,
            &task,
            call,
            "астролябия спрятана внутри старинного деревянного сундука",
        )
        .await;
    }
    for (actor, mode, expected) in [
        (&a, HistoryGenerationMode::Vector, "астролябии"),
        (&b, HistoryGenerationMode::Fusion, "сундука"),
    ] {
        let previous = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
        SettingsApi::replace(
            previous.revision,
            HistoryGenerationSettings {
                mode,
                active_messages: 1,
                max_results: 1,
                ..previous.value
            },
        )
        .unwrap();
        let request = player(actor, 0, "астролябия");
        let (task, call) = game.begin(&request).await;
        let evidence = call.context.prepared_knowledge.as_deref().unwrap();
        assert_eq!(evidence.matches("event=").count(), 1);
        assert!(evidence.contains(expected), "{mode:?} {evidence}");
        let own = call
            .context
            .view
            .messages()
            .into_iter()
            .find(|message| message.content.contains(expected))
            .unwrap();
        assert!(evidence.contains(&format!("event={} ", own.event_id.0)));
        game.finish_turn(&request, &task, call, "confirmed").await;
    }
    game.stop().await;
    assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
}
