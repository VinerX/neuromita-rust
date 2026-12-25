use super::*;
#[test]
fn global_reset_and_backup_first_purge_are_fenced_and_preserve_protected_records() {
    use crate::timeline::{
        GlobalAction,
        conversation::{ConversationMessage, ConversationSpeaker},
        domain,
    };
    let folder = path("database");
    std::fs::create_dir(&folder).unwrap();
    let open = || {
        SessionTimeline::from_config(crate::timeline::TimelineConfig::Persistent {
            database: folder.join("timeline.sqlite3"),
        })
        .unwrap()
    };
    let mut timeline = open();
    let mut epochs = timeline.observe_context_epoch(CharacterId::Kind);
    let stale = timeline
        .review_global(GlobalAction::ResetHistories)
        .unwrap();
    let message = ConversationMessage::new(
        "start",
        ConversationSpeaker::Player,
        json!("Hello"),
        [CharacterId::Crazy, CharacterId::Kind],
    );
    timeline
        .append_test_fact("global-history", message.into_draft().unwrap())
        .unwrap();
    assert!(timeline.prepare_global(stale).is_err());
    let id = MemoryId::new();
    let protected = MemoryId::new();
    memory(&mut timeline, id, "remove", MemoryState::Active, false);
    memory(&mut timeline, protected, "keep", MemoryState::Active, true);
    let review = timeline
        .review_global(GlobalAction::ResetHistories)
        .unwrap();
    assert_eq!(
        (review.messages(), review.memories(), review.protected()),
        (1, 1, 1)
    );
    let batch = timeline.prepare_global(review).unwrap();
    let owner = std::sync::Mutex::new(timeline);
    let root = path("global");
    assert!(batch.apply(&owner, &root).unwrap().is_none());
    assert!(epochs.has_changed().unwrap());
    assert!(*epochs.borrow_and_update() > 0);
    let preview = || {
        let timeline = owner.lock().unwrap();
        let review = timeline.review_global(GlobalAction::PurgeDeleted).unwrap();
        assert_eq!(review.memories(), 1);
        timeline.prepare_global(review).unwrap()
    };
    let facts = {
        let timeline = owner.lock().unwrap();
        timeline.store.world(timeline.branch).unwrap()
    };
    assert!(domain::launcher_messages(&facts).is_empty());
    assert!(domain::character_messages(&facts, CharacterId::Kind).is_empty());
    let mut launcher = domain::LauncherMessageProjection::default();
    for fact in &facts {
        launcher.observe(fact, |_, _, _| {});
    }
    assert_eq!(launcher.messages().len(), 0);
    std::fs::write(&root, b"occupied").unwrap();
    assert!(preview().apply(&owner, &root).is_err());
    std::fs::remove_file(&root).unwrap();
    let dir = preview().apply(&owner, &root).unwrap().unwrap();
    assert_eq!(std::fs::read_dir(dir).unwrap().count(), 1);
    drop(owner);
    let timeline = open();
    let facts = timeline.store.world(timeline.branch).unwrap();
    assert!(domain::launcher_messages(&facts).is_empty());
    let book =
        crate::timeline::character_projection::character_memories_at(&facts, CharacterId::Crazy)
            .unwrap();
    assert!(book.get(id).is_none());
    assert!(book.get(protected).unwrap().protected);
    assert!(
        !timeline
            .review_global(GlobalAction::PurgeDeleted)
            .unwrap()
            .can_apply()
    );
    drop(timeline);
    std::fs::remove_dir_all(folder).unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(feature = "sqlite-system")]
fn prepare_hardcore(timeline: &mut SessionTimeline) -> uuid::Uuid {
    let snapshot = |sha: &str| {
        json!({"version":1,"snapshot_id":uuid::Uuid::new_v4(),
        "sha256":sha.repeat(64),"scene":"KindHouse"})
    };
    let operation = uuid::Uuid::new_v4();
    let branch = timeline.selection().branch_id;
    timeline
        .unity_session_command(
            "prepare",
            json!({
                "kind":"hardcore_new","operation_id":operation,"expected_branch_id":branch.0,
                "snapshot":snapshot("a"),"initial_world":snapshot("b")
            }),
        )
        .unwrap();
    operation
}

#[cfg(feature = "sqlite-system")]
#[test]
fn hardcore_blocks_global_maintenance_on_writable_sandbox_view() {
    use crate::timeline::{GlobalAction, TimelineConfig};
    let folder = path("hardcore-sandbox-view");
    std::fs::create_dir(&folder).unwrap();
    let mut main = SessionTimeline::from_config(TimelineConfig::Persistent {
        database: folder.join("timeline.sqlite3"),
    })
    .unwrap();
    let branch = main.selection().branch_id;
    for state in [MemoryState::Active, MemoryState::Deleted] {
        memory(&mut main, MemoryId::new(), "private", state, false);
    }
    let batches = [GlobalAction::ResetHistories, GlobalAction::PurgeDeleted].map(|action| {
        let review = main.review_global(action).unwrap();
        assert_eq!(review.memories(), 1);
        (action, main.prepare_global(review).unwrap())
    });
    let operation = prepare_hardcore(&mut main);
    for name in ["commit", "ack"] {
        main.unity_session_command(name, json!({"operation_id":operation}))
            .unwrap();
    }
    assert!(main.hardcore_selected().unwrap());
    main.assert_gameplay_ready().unwrap();
    let sandbox = main.sandbox_view().unwrap();
    assert_eq!(sandbox.selection().branch_id, branch);
    sandbox.assert_sandbox_write().unwrap();
    let before = sandbox.store.world(branch).unwrap();
    let at = main.anchor();
    let owner = std::sync::Mutex::new(sandbox);
    for (action, batch) in batches {
        let error = owner.lock().unwrap().review_global(action).unwrap_err();
        assert!(matches!(error, TimelineError::Invalid(_)));
        assert_eq!(batch.apply(&owner, &folder), Err(error.to_string()));
    }
    assert!(!folder.join("Backups").exists());
    assert_eq!(main.anchor(), at);
    assert_eq!(main.store.world(branch).unwrap(), before);
    drop(owner);
    drop(main);
    std::fs::remove_dir_all(folder).unwrap();
}

#[cfg(feature = "sqlite-system")]
#[test]
fn hardcore_rejects_global_and_individual_maintenance_before_backup() {
    use crate::timeline::{GlobalAction, TimelineConfig};
    let folder = path("hardcore-maintenance");
    std::fs::create_dir(&folder).unwrap();
    let open = || {
        SessionTimeline::from_config(TimelineConfig::Persistent {
            database: folder.join("timeline.sqlite3"),
        })
        .unwrap()
    };
    let mut timeline = open();
    let id = MemoryId::new();
    memory(&mut timeline, id, "private", MemoryState::Deleted, false);
    let review = timeline.review_global(GlobalAction::PurgeDeleted).unwrap();
    let batch = timeline.prepare_global(review).unwrap();
    let reset = timeline
        .review_global(GlobalAction::ResetHistories)
        .unwrap();
    let purge = timeline
        .preview_memory_purge(timeline.selection(), CharacterId::Crazy, &[id])
        .unwrap();
    let operation = prepare_hardcore(&mut timeline);
    for name in ["commit", "ack"] {
        for action in [GlobalAction::ResetHistories, GlobalAction::PurgeDeleted] {
            assert_eq!(
                timeline.review_global(action),
                Err(TimelineError::Invalid(
                    "Unity session transition requires reconciliation"
                ))
            );
        }
        timeline
            .unity_session_command(name, json!({"operation_id":operation}))
            .unwrap();
    }
    let at = timeline.anchor();
    assert!(timeline.assert_gameplay_ready().is_ok());
    assert!(timeline.assert_sandbox_write().is_err());
    let selection = timeline.selection();
    let mut draft = EventDraft::new(EventKind::CharacterContextReset);
    draft.observers.insert(CharacterId::Crazy);
    let guard = crate::timeline::domain::AppendGuard {
        selection_generation: selection.generation,
        context: None,
        accepted_reply_revision: None,
    };
    let result = timeline.store.append_sandbox(
        selection.branch_id,
        at.through,
        "direct-reset",
        json!({}),
        vec![draft],
        guard,
    );
    assert!(matches!(
        result,
        Err(TimelineError::Invalid(
            "Hardcore history is read-only outside exact gameplay"
        ))
    ));
    assert!(
        timeline
            .reset_character_context(
                selection,
                CharacterId::Crazy,
                crate::identity::EventId::new()
            )
            .is_err()
    );
    let record = MemoryRecord::fact(MemoryId::new(), MemoryPriority::Normal, "import");
    assert!(
        timeline
            .append_character_portable_changes(
                CharacterId::Crazy,
                selection,
                at,
                0,
                &[MemoryChange::Upsert(record)],
                &Default::default()
            )
            .is_err()
    );
    assert_eq!(timeline.anchor(), at);
    let owner = std::sync::Mutex::new(timeline);
    assert!(batch.apply(&owner, &folder).is_err());
    assert!(!folder.join("Backups").exists());
    let mut timeline = owner.into_inner().unwrap();
    assert!(timeline.prepare_global(reset).is_err());
    assert!(timeline.commit_memory_purge(&purge).is_err());
    assert!(timeline.restore_memory_backup(&purge.backup()).is_err());
    drop(timeline);
    let timeline = open();
    assert_eq!(timeline.anchor(), at);
    for action in [GlobalAction::ResetHistories, GlobalAction::PurgeDeleted] {
        assert!(timeline.review_global(action).is_err());
    }
    assert_eq!(timeline.anchor(), at);
    drop(timeline);
    std::fs::remove_dir_all(folder).unwrap();
}
