use std::collections::BTreeMap;

use crate::{
    identity::{CharacterId, EventId},
    memory::{
        MAX_MEMORY_EDIT_CHANGES, MemoryChange, MemoryCommand, MemoryRecord, MemoryRelation,
        ProvenancedRelation,
    },
    timeline::{
        ContextAnchor, SessionTimeline, domain::TimelineError, selection::TimelineSelection,
    },
};

/// A presenter-facing, immutable view of one character's retained knowledge.
/// Its private selection token prevents edits after switching Timeline branches.
#[derive(Debug, Clone)]
pub struct CharacterMemorySnapshot {
    pub(crate) character: CharacterId,
    pub(crate) anchor: ContextAnchor,
    pub(crate) records: Vec<MemoryRecord>,
    pub(crate) relations: Vec<MemoryRelation>,
    pub(crate) explicit_relations: Vec<MemoryRelation>,
    pub(crate) extracted_relations: Vec<ProvenancedRelation>,
    pub(crate) memory_revision: Option<EventId>,
    pub(crate) context_epoch: u64,
    pub(crate) source_revisions: BTreeMap<crate::memory::MemoryId, u64>,
    pub(crate) selection: TimelineSelection,
}

impl CharacterMemorySnapshot {
    pub fn character(&self) -> CharacterId {
        self.character
    }

    pub fn anchor(&self) -> ContextAnchor {
        self.anchor
    }

    pub fn records(&self) -> &[MemoryRecord] {
        &self.records
    }

    pub fn relations(&self) -> &[MemoryRelation] {
        &self.relations
    }

    pub fn explicit_relations(&self) -> &[MemoryRelation] {
        &self.explicit_relations
    }

    pub fn source_revision(&self, source: crate::memory::MemoryId) -> Option<u64> {
        self.source_revisions.get(&source).copied()
    }

    pub fn extracted_relations(&self) -> &[ProvenancedRelation] {
        &self.extracted_relations
    }

    /// Branch selection, character memory revision and context-reset epoch,
    /// without treating unrelated Timeline appends as memory-edit conflicts.
    pub(crate) fn matches_version(&self, other: &Self) -> bool {
        self.character == other.character
            && self.selection == other.selection
            && self.anchor.branch_id == other.anchor.branch_id
            && self.records == other.records
            && self.relations == other.relations
            && self.explicit_relations == other.explicit_relations
            && self.extracted_relations == other.extracted_relations
            && self.memory_revision == other.memory_revision
            && self.context_epoch == other.context_epoch
            && self.source_revisions == other.source_revisions
    }
}

#[derive(Debug, Clone)]
pub struct MemoryEditResult {
    pub applied: Vec<MemoryChange>,
    pub snapshot: CharacterMemorySnapshot,
}

/// Construct the character-owned projection from the authoritative Timeline snapshot.
/// The Timeline module itself must not know about presenter-facing character DTOs.
pub(crate) fn read_memory_snapshot(
    timeline: &SessionTimeline,
    character: CharacterId,
) -> Result<CharacterMemorySnapshot, TimelineError> {
    let (selection, anchor, world) = timeline.selected_world_snapshot()?;
    let projection =
        crate::timeline::character_projection::character_memories_at(&world, character)?;
    let records = projection.all();
    let relations = projection.relations();
    let explicit_relations = projection.explicit_relations().cloned().collect();
    let extracted_relations = projection.extracted_relations_at(0);
    let memory_revision =
        crate::timeline::character_projection::character_memory_revision_at(&world, character);
    let context_epoch = timeline.admission(character, selection)?.context_epoch;
    let source_revisions = projection.source_revisions();
    Ok(CharacterMemorySnapshot {
        character,
        anchor,
        records,
        relations,
        explicit_relations,
        extracted_relations,
        memory_revision,
        context_epoch,
        source_revisions,
        selection,
    })
}

fn lore_world_start(world: &[crate::timeline::domain::TimelineFact], now: u64) -> u64 {
    use crate::timeline::domain::EventKind;
    let mut earliest = now;
    for fact in world {
        let draft = &fact.draft;
        match draft.kind {
            EventKind::CharacterMemoryChanged => {
                if let Some(date) = draft
                    .payload
                    .get("change")
                    .and_then(|change| change.get("value"))
                    .and_then(|record| record.get("lore_date"))
                    .and_then(|date| {
                        serde_json::from_value::<crate::memory::LoreDate>(date.clone()).ok()
                    })
                    && date.world_start_unix_ms > 0
                {
                    return date.world_start_unix_ms;
                }
            }
            EventKind::PlayerMessage | EventKind::CharacterMessage
                if draft.occurred_at_unix_ms > 0 =>
            {
                earliest = earliest.min(draft.occurred_at_unix_ms);
            }
            _ => {}
        }
    }
    earliest
}

/// Resolve the command inside the character boundary, then atomically persist
/// the derived changes with Timeline's existing guarded append operation.
#[cfg(test)]
pub(crate) fn edit_memory_snapshot(
    timeline: &mut SessionTimeline,
    character: CharacterId,
    expected: &CharacterMemorySnapshot,
    commands: &[MemoryCommand],
) -> Result<MemoryEditResult, TimelineError> {
    edit_memory_with_capacity(timeline, character, expected, commands, None)
}

pub(super) fn edit_memory_with_capacity(
    timeline: &mut SessionTimeline,
    character: CharacterId,
    expected: &CharacterMemorySnapshot,
    commands: &[MemoryCommand],
    capacity: Option<crate::memory::EvictionPolicy>,
) -> Result<MemoryEditResult, TimelineError> {
    apply_memory_batch(
        timeline,
        character,
        expected,
        commands,
        MemoryBatch::Edit(capacity),
    )
}

pub(super) fn initialize_prompt_memory(
    timeline: &mut SessionTimeline,
    character: CharacterId,
    expected: &CharacterMemorySnapshot,
    commands: &[MemoryCommand],
    scope: Option<&crate::identity::HardcoreTurnScope>,
) -> Result<MemoryEditResult, TimelineError> {
    if !commands.iter().all(|command| {
        matches!(
            command,
            MemoryCommand::SeedFromPrompt { .. }
                | MemoryCommand::SeedIsland { .. }
                | MemoryCommand::LinkEntities(_)
        )
    }) {
        return Err(TimelineError::Invalid(
            "invalid prompt initialization command",
        ));
    }
    apply_memory_batch(
        timeline,
        character,
        expected,
        commands,
        MemoryBatch::Initialize(scope),
    )
}

enum MemoryBatch<'a> {
    Edit(Option<crate::memory::EvictionPolicy>),
    Initialize(Option<&'a crate::identity::HardcoreTurnScope>),
}

fn apply_memory_batch(
    timeline: &mut SessionTimeline,
    character: CharacterId,
    expected: &CharacterMemorySnapshot,
    commands: &[MemoryCommand],
    batch: MemoryBatch<'_>,
) -> Result<MemoryEditResult, TimelineError> {
    if expected.character != character {
        return Err(TimelineError::ConcurrentWrite);
    }
    let limit = match &batch {
        MemoryBatch::Initialize(_) => crate::memory::MAX_PROMPT_INITIALIZATION_CHANGES,
        MemoryBatch::Edit(_) => MAX_MEMORY_EDIT_CHANGES,
    };
    if commands.is_empty() || commands.len() > limit {
        return Err(TimelineError::Invalid("invalid memory operation count"));
    }
    if commands
        .iter()
        .any(|command| matches!(command, MemoryCommand::Delete { .. }))
    {
        return Err(TimelineError::Invalid("hard deletion is not a user edit"));
    }
    let (selection, anchor, world) = timeline.selected_world_snapshot()?;
    if selection != expected.selection
        || anchor.branch_id != expected.anchor.branch_id
        || timeline.admission(character, selection)?.context_epoch != expected.context_epoch
    {
        return Err(TimelineError::ConcurrentWrite);
    }
    let memories = crate::timeline::character_projection::character_memories_at(&world, character)?;
    if memories.all() != expected.records
        || memories.relations() != expected.relations
        || memories
            .explicit_relations()
            .ne(expected.explicit_relations.iter())
        || memories.extracted_relations_at(0) != expected.extracted_relations
        || crate::timeline::character_projection::character_memory_revision_at(&world, character)
            != expected.memory_revision
        || memories.source_revisions() != expected.source_revisions
    {
        return Err(TimelineError::ConcurrentWrite);
    }
    let start = commands
        .iter()
        .any(|command| {
            matches!(
                command,
                MemoryCommand::SeedFromPrompt {
                    days_before_start: Some(_),
                    ..
                }
            )
        })
        .then(|| lore_world_start(&world, chrono::Utc::now().timestamp_millis() as u64));
    let (changes, scope) = match batch {
        MemoryBatch::Initialize(scope) => (memories.resolve_prompt(commands, start), scope),
        MemoryBatch::Edit(capacity) => (memories.resolve_batch(commands, start, capacity), None),
    };
    let changes = changes.map_err(TimelineError::Invalid)?;
    if changes.len() > limit {
        return Err(TimelineError::Invalid("memory change limit exceeded"));
    }
    if !changes.is_empty() {
        timeline.append_character_memory_changes(
            character,
            selection,
            anchor,
            expected.context_epoch,
            &changes,
            scope,
        )?;
    }
    Ok(MemoryEditResult {
        applied: changes,
        snapshot: read_memory_snapshot(timeline, character)?,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use tokio_util::sync::CancellationToken;

    use crate::{
        character::{CharacterError, CharacterId, CharacterRegistry},
        memory::{MemoryCommand, MemoryId, MemoryPriority, MemoryState},
        timeline::SessionTimeline,
    };

    #[test]
    fn dated_lore_uses_shared_world_start_after_reset_and_sqlite_reopen() {
        use super::{edit_memory_snapshot, read_memory_snapshot};
        use crate::timeline::{
            TimelineConfig,
            domain::{BranchId, EventDraft, EventKind, SessionId},
        };
        let path = std::env::temp_dir().join(format!("lore-{}.db", uuid::Uuid::new_v4()));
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
        let seed = |timeline: &mut SessionTimeline, character, days| {
            let old = read_memory_snapshot(timeline, character).unwrap();
            let command = MemoryCommand::SeedFromPrompt {
                priority: MemoryPriority::Normal,
                content: format!("private {character}"),
                entities: Vec::new(),
                rag_only: true,
                days_before_start: Some(days),
            };
            edit_memory_snapshot(timeline, character, &old, &[command]).unwrap();
            let snapshot = read_memory_snapshot(timeline, character).unwrap();
            assert_eq!(snapshot.records().len(), 1);
            let record = &snapshot.records()[0];
            assert_eq!(record.content, format!("private {character}"));
            let date = record.lore_date.unwrap();
            assert_eq!(date.world_start_unix_ms, 1_700_000_000_000);
            assert_eq!(
                date.age_days(date.world_start_unix_ms + 86_400_000),
                u64::from(days) + 1
            );
            assert_eq!(date.age_days(0), u64::from(days));
            record.id
        };
        let mut timeline = open();
        let mut input = EventDraft::new(EventKind::PlayerMessage);
        input.actor = Some("player".into());
        input.observers.insert(CharacterId::Crazy);
        input.occurred_at_unix_ms = 1_700_000_000_000;
        timeline.append_test_fact("early", input).unwrap();
        let id = seed(&mut timeline, CharacterId::Crazy, 180);
        let head = timeline.anchor();
        assert_eq!(id, seed(&mut timeline, CharacterId::Crazy, 180));
        assert_eq!(timeline.anchor(), head);
        let mut checkpoint = EventDraft::new(EventKind::Checkpoint);
        let point = checkpoint.id;
        checkpoint
            .payload
            .insert("snapshot".into(), serde_json::json!({}));
        timeline.append_test_fact("point", checkpoint).unwrap();
        let mut reset = EventDraft::new(EventKind::CharacterContextReset);
        reset.observers.insert(CharacterId::Crazy);
        timeline.append_test_fact("reset", reset).unwrap();
        drop(timeline);
        let mut timeline = open();
        let mut later = EventDraft::new(EventKind::PlayerMessage);
        later.actor = Some("player".into());
        later.observers.insert(CharacterId::Kind);
        later.occurred_at_unix_ms = 1_600_000_000_000;
        timeline.append_test_fact("backdated", later).unwrap();
        assert_ne!(id, seed(&mut timeline, CharacterId::Kind, 7));
        assert_eq!(id, seed(&mut timeline, CharacterId::Crazy, 180));
        let parent = timeline.selection();
        timeline
            .fork_and_select_checkpoint(point, BranchId::new(), parent, timeline.anchor().through)
            .unwrap();
        assert!(
            read_memory_snapshot(&timeline, CharacterId::Kind)
                .unwrap()
                .records()
                .is_empty()
        );
        assert_eq!(id, seed(&mut timeline, CharacterId::Crazy, 180));
        assert_ne!(id, seed(&mut timeline, CharacterId::Kind, 7));
        drop(timeline);
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn memory_edits_are_character_owned_versioned_and_soft_delete_only() {
        let stop = CancellationToken::new();
        let (registry, tasks) = CharacterRegistry::spawn(
            Arc::new(Mutex::new(SessionTimeline::new())),
            stop.clone(),
            16,
        );
        let mita = registry.get(CharacterId::Crazy).unwrap();
        let kind = registry.get(CharacterId::Kind).unwrap();
        let before = mita.memories().await.unwrap();
        assert!(before.records.is_empty());
        let added = mita
            .edit_memories(
                before.clone(),
                vec![MemoryCommand::Add {
                    priority: MemoryPriority::High,
                    content: "A remembered detail".into(),
                }],
            )
            .await
            .unwrap();
        assert_eq!(added.applied.len(), 1);
        let record = &added.snapshot.records[0];
        let id = record.id;
        assert_eq!(record.content, "A remembered detail");
        assert!(kind.memories().await.unwrap().records.is_empty());
        assert!(matches!(
            mita.edit_memories(before, vec![MemoryCommand::Forget { id }])
                .await,
            Err(CharacterError::StaleState)
        ));
        assert!(matches!(
            kind.edit_memories(added.snapshot.clone(), vec![MemoryCommand::Forget { id }])
                .await,
            Err(CharacterError::StaleState)
        ));
        assert!(
            mita.edit_memories(added.snapshot.clone(), vec![MemoryCommand::Delete { id }])
                .await
                .is_err()
        );
        assert_eq!(mita.memories().await.unwrap().records.len(), 1);
        let secured = mita
            .edit_memories(
                added.snapshot,
                vec![MemoryCommand::SetProtection {
                    id,
                    protected: true,
                }],
            )
            .await
            .unwrap();
        assert!(
            mita.edit_memories(
                secured.snapshot.clone(),
                vec![MemoryCommand::SoftDelete { id }]
            )
            .await
            .is_err()
        );
        let unlocked = mita
            .edit_memories(
                secured.snapshot,
                vec![MemoryCommand::SetProtection {
                    id,
                    protected: false,
                }],
            )
            .await
            .unwrap();
        let deleted = mita
            .edit_memories(unlocked.snapshot, vec![MemoryCommand::SoftDelete { id }])
            .await
            .unwrap();
        assert_eq!(deleted.snapshot.records[0].state, MemoryState::Deleted);
        assert_eq!(deleted.snapshot.records[0].id, id);
        assert_eq!(kind.memories().await.unwrap().records.len(), 0);
        let invalid = mita
            .edit_memories(
                deleted.snapshot,
                vec![MemoryCommand::Restore {
                    id: MemoryId::new(),
                }],
            )
            .await;
        assert!(invalid.is_err());
        stop.cancel();
        for task in tasks {
            task.await.unwrap();
        }
    }

    #[test]
    fn context_reset_invalidates_only_the_affected_character_memory_editor() {
        use crate::{identity::EventId, timeline::domain::TimelineError};

        let mut timeline = SessionTimeline::new();
        let initial = super::read_memory_snapshot(&timeline, CharacterId::Crazy).unwrap();
        let other = super::read_memory_snapshot(&timeline, CharacterId::Kind).unwrap();
        let result = super::edit_memory_snapshot(
            &mut timeline,
            CharacterId::Crazy,
            &initial,
            &[MemoryCommand::Add {
                priority: MemoryPriority::Normal,
                content: "Retained across context reset".into(),
            }],
        )
        .unwrap();
        let stale = result.snapshot;
        let id = stale.records()[0].id;
        timeline
            .reset_character_context(timeline.selection(), CharacterId::Crazy, EventId::new())
            .unwrap();
        let fresh = super::read_memory_snapshot(&timeline, CharacterId::Crazy).unwrap();
        assert_eq!(stale.records(), fresh.records());
        assert_eq!(stale.memory_revision, fresh.memory_revision);
        assert_ne!(stale.context_epoch, fresh.context_epoch);
        assert_eq!(
            super::edit_memory_snapshot(
                &mut timeline,
                CharacterId::Crazy,
                &stale,
                &[MemoryCommand::Forget { id }],
            )
            .err(),
            Some(TimelineError::ConcurrentWrite),
        );
        assert_eq!(
            super::read_memory_snapshot(&timeline, CharacterId::Crazy)
                .unwrap()
                .records()[0]
                .state,
            MemoryState::Active,
        );
        let unaffected = super::edit_memory_snapshot(
            &mut timeline,
            CharacterId::Kind,
            &other,
            &[MemoryCommand::Add {
                priority: MemoryPriority::Normal,
                content: "Independent".into(),
            }],
        )
        .unwrap();
        assert_eq!(unaffected.snapshot.records().len(), 1);
        let applied = super::edit_memory_snapshot(
            &mut timeline,
            CharacterId::Crazy,
            &fresh,
            &[MemoryCommand::Forget { id }],
        )
        .unwrap();
        assert_eq!(applied.snapshot.records()[0].state, MemoryState::Forgotten);
    }

    #[cfg(feature = "sqlite-system")]
    #[test]
    fn reset_epoch_prevents_pre_restart_memory_snapshot_from_writing() {
        use crate::{
            identity::EventId,
            timeline::{
                TimelineConfig,
                domain::{BranchId, SessionId, TimelineError},
            },
        };

        let path = std::env::temp_dir().join(format!(
            "neuromita-memory-epoch-{}.db",
            uuid::Uuid::new_v4(),
        ));
        let session = SessionId::new();
        let root = BranchId::new();
        let stale = {
            let mut timeline = SessionTimeline::from_config(TimelineConfig::Sqlite {
                database: path.clone(),
                session,
                root,
            })
            .unwrap();
            let initial = super::read_memory_snapshot(&timeline, CharacterId::Crazy).unwrap();
            let result = super::edit_memory_snapshot(
                &mut timeline,
                CharacterId::Crazy,
                &initial,
                &[MemoryCommand::Add {
                    priority: MemoryPriority::Normal,
                    content: "Durable".into(),
                }],
            )
            .unwrap();
            timeline
                .reset_character_context(timeline.selection(), CharacterId::Crazy, EventId::new())
                .unwrap();
            result.snapshot
        };
        {
            let mut timeline = SessionTimeline::from_config(TimelineConfig::Sqlite {
                database: path.clone(),
                session,
                root,
            })
            .unwrap();
            let id = stale.records()[0].id;
            assert_eq!(
                super::edit_memory_snapshot(
                    &mut timeline,
                    CharacterId::Crazy,
                    &stale,
                    &[MemoryCommand::Forget { id }],
                )
                .err(),
                Some(TimelineError::ConcurrentWrite),
            );
            let fresh = super::read_memory_snapshot(&timeline, CharacterId::Crazy).unwrap();
            assert_eq!(fresh.records()[0].content, "Durable");
            assert_ne!(fresh.context_epoch, stale.context_epoch);
            assert!(
                super::edit_memory_snapshot(
                    &mut timeline,
                    CharacterId::Crazy,
                    &fresh,
                    &[MemoryCommand::Forget { id }],
                )
                .is_ok()
            );
        }
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    #[tokio::test]
    async fn replayed_values_cannot_resurrect_a_stale_memory_editor() {
        let stop = CancellationToken::new();
        let (registry, tasks) = CharacterRegistry::spawn(
            Arc::new(Mutex::new(SessionTimeline::new())),
            stop.clone(),
            16,
        );
        let mita = registry.get(CharacterId::Crazy).unwrap();
        let initial = mita
            .edit_memories(
                mita.memories().await.unwrap(),
                vec![MemoryCommand::Add {
                    priority: MemoryPriority::Normal,
                    content: "Original".into(),
                }],
            )
            .await
            .unwrap();
        let old = initial.snapshot.clone();
        let id = old.records()[0].id;
        let changed = mita
            .edit_memories(
                initial.snapshot,
                vec![MemoryCommand::Update {
                    id,
                    priority: None,
                    content: "Changed".into(),
                }],
            )
            .await
            .unwrap();
        let restored = mita
            .edit_memories(
                changed.snapshot,
                vec![MemoryCommand::Update {
                    id,
                    priority: None,
                    content: "Original".into(),
                }],
            )
            .await
            .unwrap();
        assert_eq!(old.records(), restored.snapshot.records());
        assert!(matches!(
            mita.edit_memories(old, vec![MemoryCommand::Forget { id }])
                .await,
            Err(CharacterError::StaleState)
        ));
        assert_eq!(
            mita.memories().await.unwrap().records()[0].state,
            MemoryState::Active
        );
        stop.cancel();
        for task in tasks {
            task.await.unwrap();
        }
    }

    #[tokio::test]
    async fn unrelated_timeline_and_other_character_writes_do_not_invalidate_memory_editor() {
        let stop = CancellationToken::new();
        let (registry, tasks) = CharacterRegistry::spawn(
            Arc::new(Mutex::new(SessionTimeline::new())),
            stop.clone(),
            16,
        );
        let mita = registry.get(CharacterId::Crazy).unwrap();
        let kind = registry.get(CharacterId::Kind).unwrap();
        let old_mita = mita.memories().await.unwrap();
        kind.edit_memories(
            kind.memories().await.unwrap(),
            vec![MemoryCommand::Add {
                priority: MemoryPriority::Normal,
                content: "Other character's fact".into(),
            }],
        )
        .await
        .unwrap();
        let result = mita
            .edit_memories(
                old_mita,
                vec![MemoryCommand::Add {
                    priority: MemoryPriority::Normal,
                    content: "Own character's fact".into(),
                }],
            )
            .await
            .unwrap();
        assert_eq!(result.snapshot.records().len(), 1);
        assert_eq!(kind.memories().await.unwrap().records().len(), 1);
        stop.cancel();
        for task in tasks {
            task.await.unwrap();
        }
    }
}
