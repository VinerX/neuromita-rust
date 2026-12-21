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
    for mode in [HistoryGenerationMode::Keyword, HistoryGenerationMode::Fts] {
        policy(mode);
        for (actor, own, foreign) in actors {
            let request = player(actor, 0, "quartz");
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
