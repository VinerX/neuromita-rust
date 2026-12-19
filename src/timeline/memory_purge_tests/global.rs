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
