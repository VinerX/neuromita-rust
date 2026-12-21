use super::*;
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
    knowledge(&call, &["quartz"], &["AlphaPrivate", "BetaPrivate"]);
    assert!(call.context.history_window.is_none());
    assert!(call.context.prepared_knowledge.is_none());
    game.finish_turn(&request, &task, call, "confirmed").await;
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
