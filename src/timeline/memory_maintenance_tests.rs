use serde_json::json;

use super::{
    SessionTimeline,
    domain::{EventDraft, EventKind, TimelineError},
};
use crate::{
    identity::CharacterId,
    memory::{MemoryChange, MemoryId, MemoryPriority, MemoryRecord, MemoryState},
};

fn append_memory(timeline: &mut SessionTimeline, record: MemoryRecord) {
    let mut draft = EventDraft::new(EventKind::CharacterMemoryChanged);
    draft.actor = Some(CharacterId::Crazy.to_string());
    draft.observers.insert(CharacterId::Crazy);
    draft
        .payload
        .insert("change".into(), json!(MemoryChange::Upsert(record)));
    timeline
        .append_test_fact(&format!("test-memory:{}", draft.id.0), draft)
        .unwrap();
}

#[test]
fn forked_memory_editor_inherits_canonical_facts_without_cross_branch_writes() {
    use super::domain::BranchId;
    use crate::{
        character::memory_access::{edit_memory_snapshot, read_memory_snapshot},
        memory::MemoryCommand,
    };

    let mut timeline = SessionTimeline::new();
    let baseline = read_memory_snapshot(&timeline, CharacterId::Crazy).unwrap();
    let added = edit_memory_snapshot(
        &mut timeline,
        CharacterId::Crazy,
        &baseline,
        &[MemoryCommand::Add {
            priority: MemoryPriority::High,
            content: "Shared ancestor".into(),
        }],
    )
    .unwrap();
    let ancestor_editor = added.snapshot;
    let memory_id = ancestor_editor.records()[0].id;
    let root = timeline.branch;
    let mut checkpoint = EventDraft::new(EventKind::Checkpoint);
    checkpoint.payload.insert("snapshot".into(), json!({}));
    let checkpoint_id = checkpoint.id;
    timeline
        .append_test_fact("memory:fork-checkpoint", checkpoint)
        .unwrap();
    let child = BranchId::new();
    timeline.store.fork(root, checkpoint_id, child).unwrap();
    timeline.select_branch(child, timeline.selection()).unwrap();

    let inherited = read_memory_snapshot(&timeline, CharacterId::Crazy).unwrap();
    assert_eq!(inherited.records(), ancestor_editor.records());
    assert_eq!(
        edit_memory_snapshot(
            &mut timeline,
            CharacterId::Crazy,
            &ancestor_editor,
            &[MemoryCommand::Forget { id: memory_id }],
        )
        .err(),
        Some(TimelineError::ConcurrentWrite),
    );
    let updated = edit_memory_snapshot(
        &mut timeline,
        CharacterId::Crazy,
        &inherited,
        &[MemoryCommand::Update {
            id: memory_id,
            priority: None,
            content: "Only the child changed".into(),
        }],
    )
    .unwrap();
    assert_eq!(
        updated.snapshot.records()[0].content,
        "Only the child changed"
    );

    timeline.select_branch(root, timeline.selection()).unwrap();
    let root_editor = read_memory_snapshot(&timeline, CharacterId::Crazy).unwrap();
    assert_eq!(root_editor.records()[0].content, "Shared ancestor");
    assert_eq!(root_editor.records()[0].state, MemoryState::Active);
    assert_eq!(
        edit_memory_snapshot(
            &mut timeline,
            CharacterId::Crazy,
            &updated.snapshot,
            &[MemoryCommand::Forget { id: memory_id }],
        )
        .err(),
        Some(TimelineError::ConcurrentWrite),
    );
}

#[test]
fn expiry_commits_only_due_unprotected_memories_once_and_is_character_private() {
    let mut timeline = SessionTimeline::new();
    let first = MemoryId::new();
    let protected_id = MemoryId::new();
    let late = MemoryId::new();
    for (id, protected, expiry) in [
        (first, false, 100),
        (protected_id, true, 100),
        (late, false, 200),
    ] {
        let mut record = MemoryRecord::fact(id, MemoryPriority::Normal, id.0.to_string());
        record.protected = protected;
        record.expires_at_unix_ms = Some(expiry);
        append_memory(&mut timeline, record);
    }
    let selected = timeline.selection();
    let initial = timeline.anchor();
    assert_eq!(
        timeline.expire_character_memories(selected, CharacterId::Crazy, 99),
        Ok(0)
    );
    assert_eq!(timeline.anchor(), initial);
    assert_eq!(
        timeline.expire_character_memories(selected, CharacterId::Crazy, 100),
        Ok(1)
    );
    assert_eq!(timeline.anchor().through, initial.through + 1);
    let state = timeline
        .inspect_context_at(CharacterId::Crazy, timeline.anchor())
        .unwrap()
        .memories;
    assert_eq!(state.get(first).unwrap().state, MemoryState::Forgotten);
    assert_eq!(state.get(protected_id).unwrap().state, MemoryState::Active);
    assert_eq!(state.get(late).unwrap().state, MemoryState::Active);
    assert!(
        timeline
            .inspect_context_at(CharacterId::Kind, timeline.anchor())
            .unwrap()
            .memories
            .all()
            .is_empty()
    );
    assert_eq!(
        timeline.expire_character_memories(selected, CharacterId::Crazy, 100),
        Ok(0)
    );
    assert_eq!(
        timeline.expire_character_memories(selected, CharacterId::Crazy, 200),
        Ok(1)
    );
}

#[test]
fn wrong_selection_cannot_start_expiration_maintenance() {
    let mut timeline = SessionTimeline::new();
    let old = timeline.selection();
    timeline
        .select_branch(old.branch_id, old)
        .expect("same branch can be reselected");
    assert_eq!(
        timeline.expire_character_memories(old, CharacterId::Crazy, 100),
        Err(TimelineError::ConcurrentWrite)
    );
}

#[tokio::test]
async fn startup_maintenance_replays_expiration_without_running_a_scheduler() {
    use std::sync::{Arc, Mutex};

    let mut timeline = SessionTimeline::new();
    let expired = MemoryId::new();
    let protected = MemoryId::new();
    for (id, protected_flag) in [(expired, false), (protected, true)] {
        let mut record = MemoryRecord::fact(id, MemoryPriority::Normal, id.0.to_string());
        record.protected = protected_flag;
        record.expires_at_unix_ms = Some(1);
        append_memory(&mut timeline, record);
    }
    let before = timeline.anchor().through;
    let timeline = Arc::new(Mutex::new(timeline));
    let stop = tokio_util::sync::CancellationToken::new();
    let (_, tasks) =
        crate::character::CharacterRegistry::spawn(Arc::clone(&timeline), stop.clone(), 4);
    {
        let timeline = timeline.lock().unwrap();
        assert_eq!(timeline.anchor().through, before + 1);
        let memories = timeline
            .inspect_context_at(CharacterId::Crazy, timeline.anchor())
            .unwrap()
            .memories;
        assert_eq!(memories.get(expired).unwrap().state, MemoryState::Forgotten);
        assert_eq!(memories.get(protected).unwrap().state, MemoryState::Active);
    }
    stop.cancel();
    for task in tasks {
        task.await.unwrap();
    }
}

#[test]
fn recall_is_tied_to_historical_prefix_without_restoring_it() {
    use crate::knowledge::forgotten_recall::{RecallSelector, recall_forgotten};
    let mut timeline = SessionTimeline::new();
    let id = MemoryId::new();
    let mut record = MemoryRecord::fact(id, MemoryPriority::High, "player has a blue umbrella");
    record.state = MemoryState::Forgotten;
    append_memory(&mut timeline, record);
    let captured_at = timeline.anchor();
    let snapshot = timeline
        .inspect_context_at(CharacterId::Crazy, captured_at)
        .unwrap();
    let recall = recall_forgotten(
        CharacterId::Crazy,
        snapshot.read_version.anchor,
        &snapshot.memories,
        RecallSelector::Text {
            query: "blue umbrella".into(),
            limit: 1,
        },
    )
    .unwrap();
    assert_eq!(recall.anchor, captured_at);
    assert_eq!(recall.facts.len(), 1);
    assert_eq!(recall.facts[0].record.id, id);
    assert!(
        recall_forgotten(
            CharacterId::Kind,
            timeline.anchor(),
            &timeline
                .inspect_context_at(CharacterId::Kind, timeline.anchor())
                .unwrap()
                .memories,
            RecallSelector::Text {
                query: "blue umbrella".into(),
                limit: 1
            },
        )
        .unwrap()
        .facts
        .is_empty()
    );
    let selected = timeline.selection();
    assert_eq!(
        timeline.expire_character_memories(selected, CharacterId::Crazy, u64::MAX),
        Ok(0)
    );
    assert_eq!(timeline.anchor(), captured_at);
    assert_eq!(
        timeline
            .inspect_context_at(CharacterId::Crazy, timeline.anchor())
            .unwrap()
            .memories
            .get(id)
            .unwrap()
            .state,
        MemoryState::Forgotten
    );
}

#[tokio::test]
async fn periodic_maintenance_expires_after_startup_and_exits_with_owners() {
    use std::{
        sync::{Arc, Mutex},
        time::Duration,
    };
    let mut timeline = SessionTimeline::new();
    let due = MemoryId::new();
    let protected = MemoryId::new();
    let now = crate::character::CharacterRegistry::now_unix_ms();
    for (id, protected_flag) in [(due, false), (protected, true)] {
        let mut record = MemoryRecord::fact(id, MemoryPriority::Normal, id.0.to_string());
        record.protected = protected_flag;
        record.expires_at_unix_ms = Some(now + 150);
        append_memory(&mut timeline, record);
    }
    let before = timeline.anchor().through;
    let timeline = Arc::new(Mutex::new(timeline));
    let stop = tokio_util::sync::CancellationToken::new();
    let (_, tasks) = crate::character::CharacterRegistry::spawn_with_maintenance_interval(
        Arc::clone(&timeline),
        stop.clone(),
        4,
        Duration::from_millis(10),
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let (state, anchor) = {
            let locked = timeline.lock().unwrap();
            (
                locked
                    .inspect_context_at(CharacterId::Crazy, locked.anchor())
                    .unwrap()
                    .memories,
                locked.anchor(),
            )
        };
        if state.get(due).unwrap().state == MemoryState::Forgotten {
            assert_eq!(state.get(protected).unwrap().state, MemoryState::Active);
            assert_eq!(anchor.through, before + 1);
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "periodic maintenance never expired the record"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    stop.cancel();
    for task in tasks {
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap();
    }
}

#[cfg(feature = "sqlite-system")]
#[test]
fn forgotten_recall_and_ttl_survive_sqlite_reopen_without_duplicate_expiration() {
    use super::{
        TimelineConfig,
        domain::{BranchId, SessionId},
    };
    use crate::knowledge::forgotten_recall::{RecallSelector, recall_forgotten};
    let path = std::env::temp_dir().join(format!(
        "neuromita-memory-recall-{}.db",
        uuid::Uuid::new_v4()
    ));
    let session = SessionId::new();
    let branch = BranchId::new();
    let id = MemoryId::new();
    let through = {
        let mut timeline = SessionTimeline::from_config(TimelineConfig::Sqlite {
            database: path.clone(),
            session,
            root: branch,
        })
        .unwrap();
        let mut record = MemoryRecord::fact(id, MemoryPriority::Normal, "old green umbrella");
        record.expires_at_unix_ms = Some(500);
        append_memory(&mut timeline, record);
        assert_eq!(
            timeline.expire_character_memories(timeline.selection(), CharacterId::Crazy, 500),
            Ok(1)
        );
        timeline.anchor().through
    };
    {
        let mut timeline = SessionTimeline::from_config(TimelineConfig::Sqlite {
            database: path.clone(),
            session,
            root: branch,
        })
        .unwrap();
        assert_eq!(timeline.anchor().through, through);
        assert_eq!(
            timeline.expire_character_memories(timeline.selection(), CharacterId::Crazy, 500),
            Ok(0)
        );
        let snap = timeline
            .inspect_context_at(CharacterId::Crazy, timeline.anchor())
            .unwrap();
        let recalled = recall_forgotten(
            CharacterId::Crazy,
            snap.read_version.anchor,
            &snap.memories,
            RecallSelector::Text {
                query: "green umbrella".into(),
                limit: 3,
            },
        )
        .unwrap();
        assert_eq!(recalled.facts.len(), 1);
        assert_eq!(recalled.facts[0].record.id, id);
        assert_eq!(recalled.facts[0].record.state, MemoryState::Forgotten);
        assert_eq!(timeline.anchor().through, through);
    }
    let _ = std::fs::remove_file(path);
}

#[test]
fn semantic_refresh_shares_expiry_tail_and_rejects_stale_turns() {
    use super::{domain::TimelineError, memory_expiry::MemoryProjection};
    let mut timeline = SessionTimeline::new();
    let mut pass = MemoryProjection::default();
    let mut record = MemoryRecord::fact(MemoryId::new(), MemoryPriority::Normal, "timer");
    record.expires_at_unix_ms = Some(100);
    append_memory(&mut timeline, record.clone());
    let capture = |timeline: &SessionTimeline, actor| {
        timeline
            .capture_turn(actor, None, timeline.anchor())
            .unwrap()
    };
    let before = capture(&timeline, CharacterId::Crazy);
    assert_eq!(pass.run(&mut timeline, 99), Ok(0));
    assert_eq!(pass.replayed, 1);
    assert_eq!(pass.snapshot(&timeline, before).unwrap(), vec![record]);
    assert_eq!(pass.replayed, 0);
    assert!(
        pass.snapshot(&timeline, capture(&timeline, CharacterId::Kind))
            .unwrap()
            .is_empty()
    );
    assert_eq!(pass.replayed, 0);
    assert_eq!(pass.run(&mut timeline, 100), Ok(1));
    assert_eq!(
        pass.snapshot(&timeline, before),
        Err(TimelineError::ConcurrentWrite)
    );
    let after = capture(&timeline, CharacterId::Crazy);
    let records = pass.snapshot(&timeline, after).unwrap();
    assert_eq!(pass.replayed, 1);
    let facts = timeline.read_prefix(timeline.anchor()).unwrap();
    assert_eq!(
        records,
        super::character_projection::character_memories_at(&facts, CharacterId::Crazy)
            .unwrap()
            .all()
    );
    assert_eq!(pass.run(&mut timeline, 101), Ok(0));
    assert_eq!(pass.replayed, 0);
}

#[test]
fn expiry_follows_forks_and_replays_only_the_committed_tail() {
    use super::{domain::BranchId, memory_expiry::MemoryProjection};
    let mut timeline = SessionTimeline::new();
    let mut pass = MemoryProjection::default();
    let mut record = MemoryRecord::fact(MemoryId::new(), MemoryPriority::Normal, "timer");
    record.expires_at_unix_ms = Some(100);
    append_memory(&mut timeline, record.clone());
    let root = timeline.branch;
    let mut checkpoint = EventDraft::new(EventKind::Checkpoint);
    checkpoint.payload.insert("snapshot".into(), json!({}));
    let boundary = checkpoint.id;
    timeline
        .append_test_fact("memory:deadline-fork", checkpoint)
        .unwrap();
    let child = BranchId::new();
    timeline.store.fork(root, boundary, child).unwrap();
    assert_eq!(pass.run(&mut timeline, 99), Ok(0));
    assert_eq!(pass.replayed, 2);
    assert_eq!(pass.run(&mut timeline, 99), Ok(0));
    assert_eq!(pass.replayed, 0);
    let mut protect = EventDraft::new(EventKind::CharacterMemoryChanged);
    protect.actor = Some(CharacterId::Crazy.to_string());
    protect.observers.insert(CharacterId::Crazy);
    protect.payload.insert(
        "change".into(),
        json!(MemoryChange::SetProtection {
            id: record.id,
            protected: true
        }),
    );
    timeline
        .append_test_fact("protect-on-parent", protect)
        .unwrap();
    assert_eq!(pass.run(&mut timeline, 100), Ok(0));
    assert_eq!(pass.replayed, 1);
    timeline.select_branch(child, timeline.selection()).unwrap();
    let child_len = timeline.anchor().through;
    assert_eq!(pass.run(&mut timeline, 100), Ok(1));
    assert_eq!(pass.replayed, child_len as usize);
    assert_eq!(pass.run(&mut timeline, 101), Ok(0));
    assert_eq!(pass.replayed, 1);
    timeline.select_branch(root, timeline.selection()).unwrap();
    assert_eq!(pass.run(&mut timeline, 102), Ok(0));
    assert_eq!(pass.replayed, 3);
}

#[cfg(feature = "sqlite-system")]
#[test]
fn expiry_observes_second_sqlite_writer_and_preserves_owners() {
    use super::{
        TimelineConfig,
        domain::{BranchId, SessionId},
        memory_expiry::MemoryProjection,
    };
    let path = std::env::temp_dir().join(format!("expiry-{}.db", uuid::Uuid::new_v4()));
    let session = SessionId::new();
    let root = BranchId::new();
    let open = || {
        SessionTimeline::from_config(TimelineConfig::Sqlite {
            database: path.clone(),
            session,
            root,
        })
        .unwrap()
    };
    {
        let mut reader = open();
        let mut writer = open();
        let mut pass = MemoryProjection::default();
        assert_eq!(pass.run(&mut reader, 99), Ok(0));
        for actor in [CharacterId::Crazy, CharacterId::Kind] {
            let mut record = MemoryRecord::fact(MemoryId::new(), MemoryPriority::Normal, "timer");
            record.expires_at_unix_ms = Some(100);
            let mut draft = EventDraft::new(EventKind::CharacterMemoryChanged);
            draft.actor = Some(actor.to_string());
            draft.observers.insert(actor);
            draft
                .payload
                .insert("change".into(), json!(MemoryChange::Upsert(record)));
            writer
                .append_test_fact(&format!("timer-{actor}"), draft)
                .unwrap();
        }
        assert_eq!(pass.run(&mut reader, 99), Ok(0));
        assert_eq!(pass.replayed, 2);
        assert_eq!(pass.run(&mut reader, 100), Ok(2));
        assert_eq!(pass.replayed, 0);
        let facts = reader.read_prefix(reader.anchor()).unwrap();
        assert_eq!(facts.len(), 4);
        for (fact, actor) in facts[2..]
            .iter()
            .zip([CharacterId::Crazy, CharacterId::Kind])
        {
            assert_eq!(fact.draft.observers.len(), 1);
            assert!(fact.draft.observers.contains(&actor));
            assert!(
                super::character_projection::character_memories_at(&facts, actor)
                    .unwrap()
                    .resolve_expirations(100)
                    .is_empty()
            );
        }
        assert_eq!(pass.run(&mut reader, 101), Ok(0));
        assert_eq!(pass.replayed, 2);
        assert_eq!(pass.run(&mut reader, 102), Ok(0));
        assert_eq!(pass.replayed, 0);
    }
    assert_eq!(MemoryProjection::default().run(&mut open(), 103), Ok(0));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn committed_expiry_and_selection_invalidate_memory_observers() {
    let mut timeline = SessionTimeline::new();
    let id = MemoryId::new();
    let mut record = MemoryRecord::fact(id, MemoryPriority::Normal, "expires soon");
    record.expires_at_unix_ms = Some(100);
    append_memory(&mut timeline, record);
    let mut mita = timeline.observe_memory_changes(CharacterId::Crazy);
    let mut kind = timeline.observe_memory_changes(CharacterId::Kind);
    assert!(!mita.has_changed().unwrap());
    assert_eq!(
        timeline.expire_character_memories(timeline.selection(), CharacterId::Crazy, 99),
        Ok(0)
    );
    assert!(!mita.has_changed().unwrap());
    assert_eq!(
        timeline.expire_character_memories(timeline.selection(), CharacterId::Crazy, 100),
        Ok(1)
    );
    assert!(mita.has_changed().unwrap());
    assert!(!kind.has_changed().unwrap());
    mita.borrow_and_update();
    assert_eq!(
        timeline.expire_character_memories(timeline.selection(), CharacterId::Crazy, 100),
        Ok(0)
    );
    assert!(!mita.has_changed().unwrap());
    let selected = timeline.selection();
    timeline
        .select_branch(selected.branch_id, selected)
        .unwrap();
    assert!(mita.has_changed().unwrap());
    assert!(kind.has_changed().unwrap());
    kind.borrow_and_update();
}

#[test]
fn accepted_memory_effect_notifies_after_commit_only() {
    use super::domain::AppliedEffect;
    use super::{GeneratedReply, conversation::ConversationAudience};
    use crate::{identity::RequestId, interaction::TurnIntent};
    let mut timeline = SessionTimeline::new();
    let mut mita = timeline.observe_memory_changes(CharacterId::Crazy);
    let mut other = timeline.observe_memory_changes(CharacterId::Kind);
    let turn = timeline
        .capture_turn(CharacterId::Crazy, None, timeline.anchor())
        .unwrap();
    timeline
        .append_reply(GeneratedReply {
            request: RequestId::new(),
            intent: TurnIntent::Initiate,
            turn,
            expected_revision: 0,
            content: json!([{"text":"noted"}]),
            audience: ConversationAudience::private_to(CharacterId::Crazy),
            effects: vec![AppliedEffect::CharacterMemoryChanged(MemoryChange::Upsert(
                MemoryRecord::fact(MemoryId::new(), MemoryPriority::High, "a fact"),
            ))],
        })
        .unwrap();
    assert!(mita.has_changed().unwrap());
    assert!(!other.has_changed().unwrap());
    mita.borrow_and_update();
    let failed = timeline.append_reply(GeneratedReply {
        request: RequestId::new(),
        intent: TurnIntent::Initiate,
        turn,
        expected_revision: 0,
        content: json!([{"text":"duplicate"}]),
        audience: ConversationAudience::private_to(CharacterId::Crazy),
        effects: vec![AppliedEffect::CharacterMemoryChanged(MemoryChange::Upsert(
            MemoryRecord::fact(MemoryId::new(), MemoryPriority::High, "not accepted"),
        ))],
    });
    assert!(failed.is_err());
    assert!(!mita.has_changed().unwrap());
    other.borrow_and_update();
}

#[cfg(feature = "sqlite-system")]
#[test]
#[ignore = "manual SQLite memory maintenance scaling measurement"]
fn expiry_sqlite_idle_scale() {
    use super::{
        TimelineConfig,
        domain::{BranchId, SessionId},
        memory_expiry::MemoryProjection,
    };
    use std::time::Instant;
    let path = std::env::temp_dir().join(format!("expiry-scale-{}.db", uuid::Uuid::new_v4()));
    let root = BranchId::new();
    let mut timeline = SessionTimeline::from_config(TimelineConfig::Sqlite {
        database: path.clone(),
        session: SessionId::new(),
        root,
    })
    .unwrap();
    let mut record = MemoryRecord::fact(MemoryId::new(), MemoryPriority::Normal, "due after idle");
    record.expires_at_unix_ms = Some(2_000_000);
    append_memory(&mut timeline, record);
    for size in [1000u64, 10000, 100000] {
        let mut head = timeline.anchor().through;
        while head < size {
            let count = (size - head).min(500);
            let drafts = (0..count)
                .map(|_| {
                    let mut event = EventDraft::new(EventKind::UnityEvent);
                    event.observers.insert(CharacterId::Kind);
                    event
                        .payload
                        .insert("text".into(), json!("Player entered the room"));
                    event
                })
                .collect();
            timeline
                .store
                .append(root, head, &format!("batch-{head}"), json!({}), drafts)
                .unwrap();
            head += count;
        }
        let start = Instant::now();
        for actor in CharacterId::ALL {
            assert_eq!(
                timeline.expire_character_memories(timeline.selection(), actor, 0),
                Ok(0)
            );
        }
        let previous = start.elapsed();
        let mut pass = MemoryProjection::default();
        let start = Instant::now();
        assert_eq!(pass.run(&mut timeline, 0), Ok(0));
        let cold = start.elapsed();
        assert_eq!(pass.replayed, size as usize);
        let mut idle = Vec::new();
        for minute in 1..=10 {
            let start = Instant::now();
            assert_eq!(pass.run(&mut timeline, minute * 60_000), Ok(0));
            idle.push(start.elapsed());
            assert_eq!(pass.replayed, 0);
        }
        idle.sort();
        let mut event = EventDraft::new(EventKind::UnityEvent);
        event
            .payload
            .insert("text".into(), json!("Player returned"));
        event.observers.insert(CharacterId::Crazy);
        timeline
            .append_test_fact(&format!("after-{size}"), event)
            .unwrap();
        let start = Instant::now();
        assert_eq!(pass.run(&mut timeline, 660_000), Ok(0));
        assert_eq!(pass.replayed, 1);
        println!(
            "expiry_scale size={size} legacy={previous:?} cold={cold:?} idle_median={:?} idle_max={:?} one_event={:?}",
            idle[4],
            idle[9],
            start.elapsed()
        );
    }
    drop(timeline);
    std::fs::remove_file(path).unwrap();
}
