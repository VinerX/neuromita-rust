use crate::{
    identity::CharacterId,
    reminder_contract::{
        DueSpec, FiredOccurrence, LocalDateTime, ReminderChange, ReminderKind, ReminderRecord,
        RepeatRule, TimeZoneId, UtcInstant,
    },
    timeline::{
        SessionTimeline,
        domain::BranchId,
        reminder::{self, ReminderProjection},
    },
};

fn record(local: &str, zone: &str, repeat: RepeatRule) -> ReminderRecord {
    let zone = TimeZoneId::parse(zone).unwrap();
    ReminderProjection::empty(BranchId::new(), CharacterId::Crazy)
        .apply_create(
            CharacterId::Crazy,
            ReminderKind::Reminder,
            "calendar recurrence".into(),
            DueSpec::local(LocalDateTime::parse(local).unwrap(), zone.clone()),
            repeat,
            crate::reminder_contract::LocalTimePolicy::LENIENT,
            &zone,
            UtcInstant::parse_rfc3339("2026-01-01T00:00:00Z").unwrap(),
        )
        .unwrap()
}

fn compare_index(index: &mut reminder::ReminderIndex, timeline: &SessionTimeline, expected: usize) {
    let selection = timeline.selection();
    let facts = timeline.reminder_facts(selection).unwrap();
    let (head, views) = index.refresh(timeline).unwrap();
    assert_eq!(head as usize, facts.len());
    for actor in CharacterId::ALL {
        let full = ReminderProjection::from_facts(selection.branch_id, actor, &facts).unwrap();
        let live = &views[&actor];
        assert_eq!(live.reminder_views(), full.reminder_views());
        assert_eq!(live.delivery_views(), full.delivery_views());
        assert_eq!(live.next_number(), full.next_number());
        assert_eq!(live.next_due(), full.next_due());
    }
    assert_eq!(index.replayed, expected);
}

#[test]
fn reminder_index_tracks_explicit_cutoffs_without_replaying_idle_history() {
    use crate::timeline::domain::{EventDraft, EventKind};
    let mut timeline = SessionTimeline::new();
    let mut index = reminder::ReminderIndex::default();
    let r = record("2026-01-02T12:00:00", "UTC", RepeatRule::Once);
    let now = r.due;
    let parent = timeline.selection();
    let draft = reminder::change_draft(&ReminderChange::Scheduled(r.clone()), None, now).unwrap();
    timeline.append_test_fact("index-schedule", draft).unwrap();
    let mut checkpoint = EventDraft::new(EventKind::Checkpoint);
    checkpoint
        .payload
        .insert("snapshot".into(), serde_json::json!({}));
    let boundary = checkpoint.id;
    timeline
        .append_test_fact("index-checkpoint", checkpoint)
        .unwrap();
    compare_index(&mut index, &timeline, 2);
    compare_index(&mut index, &timeline, 0);
    let fired = FiredOccurrence {
        reminder_id: r.id,
        occurrence: r.next_occurrence,
        schedule_revision: r.schedule_revision,
        character: r.character,
        kind: r.kind,
        text: r.text.clone(),
        scheduled_for: now,
        fired_at: now,
        next: None,
    };
    let draft = reminder::fired_draft(&fired, now).unwrap();
    timeline.append_test_fact("index-fire", draft).unwrap();
    compare_index(&mut index, &timeline, 1);
    let child = BranchId::new();
    timeline
        .fork_and_select_checkpoint(boundary, child, parent, timeline.anchor().through)
        .unwrap();
    compare_index(&mut index, &timeline, timeline.anchor().through as usize);
    assert!(
        index.refresh(&timeline).unwrap().1[&r.character]
            .delivery_views()
            .is_empty()
    );
    timeline
        .select_branch(parent.branch_id, timeline.selection())
        .unwrap();
    compare_index(&mut index, &timeline, 3);
    assert_eq!(
        index.refresh(&timeline).unwrap().1[&r.character]
            .delivery_views()
            .len(),
        1
    );
}

#[cfg(feature = "sqlite-system")]
#[test]
fn reminder_index_rejects_stale_schedule_after_external_commit() {
    use crate::timeline::{TimelineConfig, domain::SessionId};
    let path = std::env::temp_dir().join(format!("reminder-index-{}.db", uuid::Uuid::new_v4()));
    let root = BranchId::new();
    let session = SessionId::new();
    let open = || {
        SessionTimeline::from_config(TimelineConfig::Sqlite {
            database: path.clone(),
            session,
            root,
        })
        .unwrap()
    };
    let mut index = reminder::ReminderIndex::default();
    {
        let mut reader = open();
        let mut writer = open();
        let r = record("2026-01-02T12:00:00", "UTC", RepeatRule::Once);
        let draft =
            reminder::change_draft(&ReminderChange::Scheduled(r.clone()), None, r.due).unwrap();
        reader.append_test_fact("external-schedule", draft).unwrap();
        let (head, _) = index.refresh(&reader).unwrap();
        let delete = reminder::change_draft(
            &ReminderChange::Deleted {
                id: r.id,
                number: r.number,
                character: r.character,
            },
            None,
            r.due,
        )
        .unwrap();
        writer.append_test_fact("external-delete", delete).unwrap();
        let fired = FiredOccurrence {
            reminder_id: r.id,
            occurrence: r.next_occurrence,
            schedule_revision: r.schedule_revision,
            character: r.character,
            kind: r.kind,
            text: r.text.clone(),
            scheduled_for: r.due,
            fired_at: r.due,
            next: None,
        };
        let stale = reminder::fired_draft(&fired, r.due).unwrap();
        assert!(
            reader
                .append_reminder_facts(reader.selection(), head, "stale-fire", vec![stale])
                .is_err()
        );
        compare_index(&mut index, &reader, 1);
        let (_, views) = index.refresh(&reader).unwrap();
        assert!(views[&r.character].delivery_views().is_empty());
        assert!(views[&r.character].reminder_views().is_empty());
    }
    compare_index(&mut reminder::ReminderIndex::default(), &open(), 2);
    std::fs::remove_file(path).unwrap();
}

#[cfg(feature = "sqlite-system")]
#[test]
#[ignore = "manual SQLite reminder projection scaling measurement"]
fn reminder_sqlite_idle_scale() {
    use crate::timeline::{
        TimelineConfig,
        domain::{EventDraft, EventKind, SessionId},
    };
    use std::time::Instant;
    let path = std::env::temp_dir().join(format!("reminder-scale-{}.db", uuid::Uuid::new_v4()));
    let root = BranchId::new();
    let mut timeline = SessionTimeline::from_config(TimelineConfig::Sqlite {
        database: path.clone(),
        session: SessionId::new(),
        root,
    })
    .unwrap();
    let r = record("2026-01-02T12:00:00", "UTC", RepeatRule::Once);
    let schedule =
        reminder::change_draft(&ReminderChange::Scheduled(r.clone()), None, r.due).unwrap();
    timeline
        .append_test_fact("index-schedule", schedule)
        .unwrap();
    let world_event = || {
        let mut event = EventDraft::new(EventKind::UnityEvent);
        event.observers.insert(CharacterId::Kind);
        event
            .payload
            .insert("text".into(), serde_json::json!("Player entered the room"));
        event
    };
    for size in [1000u64, 10000, 100000] {
        let mut head = timeline.anchor().through;
        while head < size {
            let count = (size - head).min(1000);
            let drafts = (0..count).map(|_| world_event()).collect();
            timeline
                .store
                .append(
                    root,
                    head,
                    &format!("batch-{head}"),
                    serde_json::json!({}),
                    drafts,
                )
                .unwrap();
            head += count;
        }
        let start = Instant::now();
        let facts = timeline.reminder_facts(timeline.selection()).unwrap();
        let full: Vec<_> = CharacterId::ALL
            .into_iter()
            .map(|actor| ReminderProjection::from_facts(root, actor, &facts).unwrap())
            .collect();
        drop(facts);
        let previous = start.elapsed();
        let mut index = reminder::ReminderIndex::default();
        let start = Instant::now();
        let (_, views) = index.refresh(&timeline).unwrap();
        let cold = start.elapsed();
        for projection in full {
            assert_eq!(
                projection.reminder_views(),
                views[&projection.character].reminder_views()
            );
        }
        assert_eq!(index.replayed, size as usize);
        let mut idle = Vec::new();
        for _ in 0..20 {
            let start = Instant::now();
            let (_, views) = index.refresh(&timeline).unwrap();
            idle.push(start.elapsed());
            assert_eq!(views[&r.character].next_due(), Some(r.due));
            assert_eq!(index.replayed, 0);
        }
        idle.sort();
        timeline
            .append_test_fact(&format!("after-{size}"), world_event())
            .unwrap();
        let start = Instant::now();
        index.refresh(&timeline).unwrap();
        let tail = start.elapsed();
        assert_eq!(index.replayed, 1);
        println!(
            "reminder_scale size={size} legacy={previous:?} cold={cold:?} idle_median={:?} idle_p95={:?} one_event={tail:?}",
            idle[9], idle[18]
        );
    }
    drop(timeline);
    std::fs::remove_file(path).unwrap();
}

#[cfg(feature = "sqlite-system")]
mod joint_load;
