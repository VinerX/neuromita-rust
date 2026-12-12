use std::path::PathBuf;

use serde_json::json;
use uuid::Uuid;

use crate::{
    identity::{ActorId, CharacterId},
    timeline::{
        conversation::{ActorConversationMessage, append_actor_conversation_message},
        domain::{
            ActorEventAudience, ActorKey, AppendGuard, BranchId, CausalLink, CausalRelation,
            CharacterOwner, EventActor, EventDraft, EventKind, SessionId, TimelineError,
            TimelineRepository, TimelineStore,
        },
        storage::{
            archive::{export_memory, import_memory},
            assets::TimelineAssetStore,
        },
    },
};

struct TestDir(PathBuf);
impl TestDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("nm-actor-event-{}", Uuid::new_v4()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn session(repo: &mut dyn TimelineRepository) -> (SessionId, BranchId, ActorKey, ActorKey) {
    let session = SessionId::new();
    let branch = BranchId::new();
    repo.create_session(session, branch).unwrap();
    for template in CharacterId::ALL {
        repo.ensure_primary_owner(session, template).unwrap();
    }
    let primary = repo
        .ensure_primary_owner(session, CharacterId::Kind)
        .unwrap()
        .key();
    let copy = ActorKey::new(session, ActorId::new());
    repo.bind_owner(CharacterOwner::instance(copy, CharacterId::Kind))
        .unwrap();
    (session, branch, primary, copy)
}

fn guard(generation: u64) -> AppendGuard {
    AppendGuard {
        selection_generation: generation,
        context: None,
        accepted_reply_revision: None,
    }
}

fn message(from: ActorKey, to: ActorKey) -> ActorConversationMessage {
    ActorConversationMessage::new(
        "one-exact-message",
        "sender witnesses; the addressed copy does not",
        ActorEventAudience {
            speaker: EventActor::Character(from.actor),
            targets: [EventActor::Character(to.actor)].into(),
            participants: [EventActor::Player, EventActor::Character(to.actor)].into(),
            seen_by: Default::default(),
        },
    )
}

fn exact_laws(
    repo: &mut dyn TimelineRepository,
    branch: BranchId,
    primary: ActorKey,
    copy: ActorKey,
    foreign: ActorKey,
    generation: u64,
) {
    let sent = message(copy, primary);
    let fact = append_actor_conversation_message(repo, branch, 0, guard(generation), sent.clone())
        .unwrap();
    assert_eq!(fact.draft.id, sent.id);
    assert_eq!(fact.draft.kind, EventKind::CharacterMessage);
    assert!(fact.draft.actor.is_none());
    assert!(fact.draft.observers.is_empty());
    let committed = fact.draft.actor_audience.as_ref().unwrap();
    assert_eq!(committed.speaker, sent.audience.speaker);
    assert_eq!(committed.targets, sent.audience.targets);
    assert_eq!(committed.participants, sent.audience.participants);
    assert_eq!(committed.seen_by, [copy.actor].into());
    assert_eq!(
        repo.read_actor_events(branch, copy, 0, None, 1).unwrap(),
        [fact.clone()],
    );
    assert!(
        repo.read_actor_events(branch, copy, 1, None, 1)
            .unwrap()
            .is_empty()
    );
    assert!(
        repo.read_actor_events(branch, copy, 0, Some(0), 1)
            .unwrap()
            .is_empty()
    );
    assert!(
        repo.read_actor_events(branch, primary, 0, None, 1)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        repo.read_actor_events(branch, foreign, 0, None, 1),
        Err(TimelineError::NotFound),
    );
    assert_eq!(
        repo.read_actor_events(
            branch,
            ActorKey::new(copy.session, foreign.actor),
            0,
            None,
            1
        ),
        Err(TimelineError::NotFound),
    );
    assert!(
        repo.read(branch, 0, None, 2, Some(CharacterId::Kind))
            .unwrap()
            .is_empty()
    );
    assert!(
        repo.view(branch, CharacterId::Kind, None)
            .unwrap()
            .is_empty()
    );
    assert!(
        !repo
            .knows(branch, CharacterId::Kind, sent.id, None)
            .unwrap()
    );

    // Retry returns one canonical occurrence. Changing witnesses is a conflict,
    // not a second copy or retroactive audience expansion.
    assert_eq!(
        append_actor_conversation_message(repo, branch, 0, guard(generation), sent.clone())
            .unwrap(),
        fact,
    );
    let mut rewritten = sent.clone();
    rewritten.audience.seen_by.insert(primary.actor);
    assert!(matches!(
        append_actor_conversation_message(repo, branch, 0, guard(generation), rewritten),
        Err(TimelineError::Conflict)
    ));
    for role in ["speaker", "target", "participant", "witness"] {
        let mut bad = message(copy, primary);
        bad.message_id = format!("foreign-{role}");
        let foreign_speaker = EventActor::Character(foreign.actor);
        match role {
            "speaker" => bad.audience.speaker = foreign_speaker,
            "target" => {
                bad.audience.targets.insert(foreign_speaker);
            }
            "participant" => {
                bad.audience.participants.insert(foreign_speaker);
            }
            "witness" => {
                bad.audience.seen_by.insert(foreign.actor);
            }
            _ => unreachable!(),
        }
        assert!(
            matches!(
                append_actor_conversation_message(repo, branch, 1, guard(generation), bad),
                Err(TimelineError::Invalid(
                    "conversation actor is not in this session"
                ))
            ),
            "{role}"
        );
    }

    let mut mixed = fact.draft.clone();
    mixed.id = crate::timeline::EventId::new();
    mixed.observers.insert(CharacterId::Kind);
    assert!(matches!(
        repo.append(branch, 1, "invalid-mixed", json!({}), vec![mixed]),
        Err(TimelineError::Invalid("invalid exact conversation event"))
    ));

    let mut reveal = EventDraft::new(EventKind::CharacterKnowledgeRevealed);
    reveal.observers.insert(CharacterId::Kind);
    reveal
        .payload
        .insert("event_ids".into(), json!([sent.id.0.to_string()]));
    assert!(matches!(
        repo.append(branch, 1, "invalid-reveal", json!({}), vec![reveal]),
        Err(TimelineError::NotFound)
    ));

    let mut link = EventDraft::new(EventKind::SessionNote);
    link.observers.insert(CharacterId::Kind);
    link.links.push(CausalLink {
        relation: CausalRelation::CausedBy,
        event_id: sent.id,
    });
    assert!(matches!(
        repo.append(branch, 1, "invalid-link", json!({}), vec![link]),
        Err(TimelineError::NotFound)
    ));

    let mut legacy = EventDraft::new(EventKind::PlayerMessage);
    legacy.actor = Some("player".into());
    legacy.observers.insert(CharacterId::Kind);
    let encoded = serde_json::to_value(&legacy).unwrap();
    assert!(encoded.get("actor_audience").is_none());
    assert_eq!(
        serde_json::from_value::<EventDraft>(encoded).unwrap(),
        legacy
    );
    repo.append(branch, 1, "legacy-message", json!({}), vec![legacy.clone()])
        .unwrap();
    assert!(
        repo.knows(branch, CharacterId::Kind, legacy.id, None)
            .unwrap()
    );
    assert_eq!(
        repo.read_actor_events(branch, copy, 0, None, 10)
            .unwrap()
            .len(),
        1
    );
    assert!(
        repo.read_actor_events(branch, primary, 0, None, 10)
            .unwrap()
            .is_empty()
    );

    let mut checkpoint = EventDraft::new(EventKind::Checkpoint);
    checkpoint.payload.insert("snapshot".into(), json!({}));
    let checkpoint_id = checkpoint.id;
    repo.append(branch, 2, "checkpoint", json!({}), vec![checkpoint])
        .unwrap();
    let child = BranchId::new();
    repo.fork(branch, checkpoint_id, child).unwrap();
    let late = ActorConversationMessage::new(
        "after-fork",
        "only the explicit witness knows this",
        ActorEventAudience {
            speaker: EventActor::Player,
            targets: [EventActor::Character(primary.actor)].into(),
            participants: [EventActor::Character(primary.actor)].into(),
            seen_by: [copy.actor].into(),
        },
    );
    append_actor_conversation_message(repo, branch, 3, guard(generation), late).unwrap();
    assert_eq!(
        repo.read_actor_events(branch, copy, 0, None, 10)
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        repo.read_actor_events(child, copy, 0, None, 10).unwrap(),
        [fact]
    );
}

#[test]
fn actor_events_in_memory_differentiate_instances_and_sessions() {
    let mut repo = TimelineStore::new();
    let (_, branch, primary, copy) = session(&mut repo);
    let (_, _, foreign, _) = session(&mut repo);
    exact_laws(&mut repo, branch, primary, copy, foreign, 0);
}

#[cfg(feature = "sqlite-system")]
#[test]
fn actor_events_sqlite_differentiate_instances_and_sessions_after_reopen() {
    use crate::timeline::{
        selection::TimelineSelectionRepository, storage::SqliteTimelineRepository,
    };

    let dir = TestDir::new();
    let db = dir.0.join("timeline.sqlite");
    let mut repo = SqliteTimelineRepository::open(&db).unwrap();
    let (_, branch, primary, copy) = session(&mut repo);
    let (_, _, foreign, _) = session(&mut repo);
    let generation = repo.select_branch(branch, None).unwrap().generation;
    exact_laws(&mut repo, branch, primary, copy, foreign, generation);
    drop(repo);

    let reopened = SqliteTimelineRepository::open(&db).unwrap();
    assert_eq!(
        reopened
            .read_actor_events(branch, copy, 0, None, 10)
            .unwrap()
            .len(),
        2
    );
    assert!(
        reopened
            .read_actor_events(branch, primary, 0, None, 10)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn actor_events_legacy_v2_messages_are_still_readable() {
    let dir = TestDir::new();
    let assets = TimelineAssetStore::new(dir.0.join("assets"), 1024 * 1024).unwrap();
    let mut repo = TimelineStore::new();
    let (session, branch, primary, copy) = session(&mut repo);
    let mut legacy = EventDraft::new(EventKind::PlayerMessage);
    legacy.actor = Some("player".into());
    legacy.observers.insert(CharacterId::Kind);
    legacy
        .payload
        .insert("content".into(), json!("ordinary v2 message"));
    let event = legacy.id;
    repo.append(branch, 0, "legacy-message", json!({}), vec![legacy])
        .unwrap();

    let archive = export_memory(&repo, session, &assets).unwrap();
    let document = std::str::from_utf8(&archive).unwrap();
    assert!(document.contains("\"version\":2"));
    assert!(!document.contains("\"actor_audience\""));
    let mut imported = TimelineStore::new();
    import_memory(&mut imported, &archive, &assets).unwrap();
    assert!(
        imported
            .knows(branch, CharacterId::Kind, event, None)
            .unwrap()
    );
    assert!(
        imported
            .read_actor_events(branch, primary, 0, None, 1)
            .unwrap()
            .is_empty()
    );
    assert!(
        imported
            .read_actor_events(branch, copy, 0, None, 1)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn actor_events_archive_v2_preserves_exact_route_and_ids() {
    let dir = TestDir::new();
    let assets = TimelineAssetStore::new(dir.0.join("assets"), 1024 * 1024).unwrap();
    let mut repo = TimelineStore::new();
    let (session, branch, primary, copy) = session(&mut repo);
    let sent = message(copy, primary);
    let fact = append_actor_conversation_message(&mut repo, branch, 0, guard(0), sent).unwrap();
    // Verify the ordinary native archive path replays the typed append and
    // restores the roster before reading the exact branch recipient.
    let archive = export_memory(&repo, session, &assets).unwrap();
    let mut forged = serde_json::from_slice::<serde_json::Value>(&archive).unwrap();
    assert_eq!(forged["version"], 2);
    assert_eq!(
        forged["branches"][0]["events"][0]["draft"]["actor_audience"]["seen_by"],
        json!([copy.actor]),
    );
    forged["actors"]
        .as_array_mut()
        .unwrap()
        .retain(|actor| actor["actor_id"] != json!(copy.actor));
    assert!(matches!(
        import_memory(
            &mut TimelineStore::new(),
            &serde_json::to_vec(&forged).unwrap(),
            &assets
        ),
        Err(
            crate::timeline::storage::archive::SessionArchiveError::Timeline(
                TimelineError::Invalid("conversation actor is not in this session")
            )
        )
    ));
    let mut reopened = TimelineStore::new();
    import_memory(&mut reopened, &archive, &assets).unwrap();
    assert_eq!(
        reopened
            .read_actor_events(branch, copy, 0, None, 10)
            .unwrap(),
        [fact]
    );
    assert!(
        reopened
            .read_actor_events(branch, primary, 0, None, 10)
            .unwrap()
            .is_empty()
    );
}

fn incoming_for(
    repo: &mut dyn TimelineRepository,
    selection: crate::timeline::selection::TimelineSelection,
    actor: ActorKey,
    message_id: &str,
) -> crate::timeline::domain::TimelineFact {
    let branch = selection.branch_id;
    let head = repo.branch(branch).unwrap().head_sequence;
    append_actor_conversation_message(
        repo,
        branch,
        head,
        guard(selection.generation),
        ActorConversationMessage::new(
            message_id,
            message_id,
            ActorEventAudience {
                speaker: EventActor::Player,
                targets: [EventActor::Character(actor.actor)].into(),
                participants: [EventActor::Character(actor.actor)].into(),
                seen_by: [actor.actor].into(),
            },
        ),
    )
    .unwrap()
}

fn reply_as(actor: ActorKey, message_id: &str) -> ActorConversationMessage {
    let mut reply = message(actor, actor);
    reply.message_id = message_id.into();
    reply
}

fn actor_context_laws(
    repo: &mut dyn TimelineRepository,
    selection: crate::timeline::selection::TimelineSelection,
    primary: ActorKey,
    copy: ActorKey,
    foreign: ActorKey,
) {
    use crate::timeline::selection::SessionWorkspace;

    let workspace = SessionWorkspace::from_selection(selection);
    let branch = selection.branch_id;
    let mut legacy = EventDraft::new(EventKind::PlayerMessage);
    legacy.actor = Some("player".into());
    legacy.observers.insert(CharacterId::Kind);
    legacy
        .payload
        .insert("content".into(), json!("template view only"));
    let legacy_id = legacy.id;
    repo.append(branch, 0, "legacy-speech", json!({}), vec![legacy])
        .unwrap();
    let first = incoming_for(repo, selection, primary, "player-to-primary");
    let second = incoming_for(repo, selection, copy, "player-to-copy");

    let ask =
        |actor, through, trigger| workspace.capture_actor_context(repo, actor, through, trigger);
    assert_eq!(ask(foreign, None, None), Err(TimelineError::NotFound));
    assert_eq!(
        ask(primary, None, Some(second.draft.id)),
        Err(TimelineError::NotFound)
    );
    assert_eq!(
        ask(copy, Some(first.sequence), Some(second.draft.id)),
        Err(TimelineError::NotFound)
    );
    assert_eq!(
        ask(copy, None, Some(legacy_id)),
        Err(TimelineError::NotFound)
    );
    let before_primary = ask(primary, None, Some(first.draft.id)).unwrap();
    let before_copy = ask(copy, None, Some(second.draft.id)).unwrap();
    assert_eq!(before_primary.messages(), [first.clone()]);
    assert_eq!(before_copy.messages(), [second.clone()]);
    assert_eq!(before_copy.admission().owner(), copy);
    assert_eq!(before_copy.admission().through(), second.sequence);

    // The identical template cannot author a different instance's accepted text.
    assert!(matches!(
        workspace.accept_actor_message(
            repo,
            before_copy.admission(),
            reply_as(primary, "wrong-sender")
        ),
        Err(TimelineError::Invalid(
            "append does not belong to exact turn owner"
        ))
    ));
    let legacy_guard = AppendGuard {
        selection_generation: selection.generation,
        context: Some(AppendGuard::template_context(
            CharacterId::Kind,
            0,
            Some(legacy_id),
        )),
        accepted_reply_revision: None,
    };
    assert!(matches!(
        append_actor_conversation_message(
            repo,
            branch,
            3,
            legacy_guard,
            reply_as(copy, "wrong-scope")
        ),
        Err(TimelineError::Invalid(
            "template guard cannot authorize exact event"
        ))
    ));

    let mut legacy_reset = EventDraft::new(EventKind::CharacterContextReset);
    legacy_reset.observers.insert(CharacterId::Kind);
    repo.append(branch, 3, "legacy-reset", json!({}), vec![legacy_reset])
        .unwrap();
    let legacy_epoch = repo.context_epoch(branch, CharacterId::Kind).unwrap();
    let accepted = workspace
        .accept_actor_message(
            repo,
            before_copy.admission(),
            reply_as(copy, "copy-accepted"),
        )
        .unwrap();
    assert!(accepted.witnessed_by_actor(copy));

    assert_eq!(
        workspace.reset_actor_context(repo, selection, foreign, crate::timeline::EventId::new()),
        Err(TimelineError::NotFound)
    );
    let reset = workspace
        .reset_actor_context(repo, selection, copy, crate::timeline::EventId::new())
        .unwrap();
    assert_eq!(
        repo.context_epoch(branch, CharacterId::Kind).unwrap(),
        legacy_epoch
    );
    assert_eq!(
        repo.actor_context_epoch_at(branch, primary, None).unwrap(),
        0
    );
    assert_eq!(
        repo.actor_context_epoch_at(branch, copy, Some(accepted.sequence))
            .unwrap(),
        0
    );
    assert_eq!(
        repo.actor_context_epoch_at(branch, copy, None).unwrap(),
        reset.sequence
    );
    assert_eq!(
        workspace.accept_actor_message(repo, before_copy.admission(), reply_as(copy, "stale")),
        Err(TimelineError::ConcurrentWrite)
    );
    // The primary's captured context remains valid after its duplicate is reset.
    let primary_reply = workspace
        .accept_actor_message(
            repo,
            before_primary.admission(),
            reply_as(primary, "primary-accepted"),
        )
        .unwrap();
    assert!(primary_reply.witnessed_by_actor(primary));

    assert_eq!(
        workspace.capture_actor_context(repo, copy, None, Some(second.draft.id)),
        Err(TimelineError::NotFound)
    );
    let now = workspace
        .capture_actor_context(repo, copy, None, None)
        .unwrap();
    assert_eq!(now.admission().epoch(), reset.sequence);
    assert!(now.messages().is_empty());
    assert_eq!(
        workspace
            .capture_actor_context(repo, copy, Some(second.sequence), Some(second.draft.id))
            .unwrap()
            .messages(),
        [second.clone()],
    );
    assert!(
        repo.read_actor_events(branch, copy, 0, None, 10)
            .unwrap()
            .contains(&second)
    );

    let next = incoming_for(repo, selection, copy, "post-reset");
    assert_eq!(
        workspace
            .capture_actor_context(repo, copy, None, Some(next.draft.id))
            .unwrap()
            .messages(),
        [next],
    );
}

#[test]
fn actor_context_memory_isolates_instance_reset_and_guard() {
    use crate::timeline::selection::SessionWorkspace;

    let mut repo = TimelineStore::new();
    let (_, branch, primary, copy) = session(&mut repo);
    let (_, foreign_branch, foreign, _) = session(&mut repo);
    let mut workspace = SessionWorkspace::default();
    let selection = workspace.select(&repo, branch, None).unwrap();
    actor_context_laws(&mut repo, selection, primary, copy, foreign);
    let still_pending = workspace
        .capture_actor_context(&repo, copy, None, None)
        .unwrap();
    let different = workspace
        .select(&repo, foreign_branch, Some(selection))
        .unwrap();
    workspace.select(&repo, branch, Some(different)).unwrap();
    assert_eq!(
        workspace.accept_actor_message(&mut repo, still_pending.admission(), reply_as(copy, "aba")),
        Err(TimelineError::ConcurrentWrite)
    );
}

#[cfg(feature = "sqlite-system")]
#[test]
fn actor_context_sqlite_isolates_instance_reset_and_durable_aba() {
    use crate::timeline::{
        selection::{SessionWorkspace, TimelineSelectionRepository},
        storage::SqliteTimelineRepository,
    };

    let dir = TestDir::new();
    let db = dir.0.join("actor-context.sqlite");
    let mut repo = SqliteTimelineRepository::open(&db).unwrap();
    let (_, branch, primary, copy) = session(&mut repo);
    let (_, foreign_branch, foreign, _) = session(&mut repo);
    let selection = repo.select_branch(branch, None).unwrap();
    actor_context_laws(&mut repo, selection, primary, copy, foreign);

    let stale_workspace = SessionWorkspace::from_selection(selection);
    let pending = stale_workspace
        .capture_actor_context(&repo, copy, None, None)
        .unwrap();
    // A different connection switches away and back. The originating workspace
    // has not seen the change, so the guard inside SQLite must reject the write.
    let mut peer = SqliteTimelineRepository::open(&db).unwrap();
    let other = peer.select_branch(foreign_branch, Some(selection)).unwrap();
    peer.select_branch(branch, Some(other)).unwrap();
    let before = repo.branch(branch).unwrap().head_sequence;
    assert_eq!(
        stale_workspace.accept_actor_message(
            &mut repo,
            pending.admission(),
            reply_as(copy, "durable-aba")
        ),
        Err(TimelineError::ConcurrentWrite)
    );
    assert_eq!(repo.branch(branch).unwrap().head_sequence, before);
}

#[test]
fn actor_context_archive_v2_retains_reset_epoch_and_original_facts() {
    use crate::timeline::selection::SessionWorkspace;

    let dir = TestDir::new();
    let assets = TimelineAssetStore::new(dir.0.join("assets"), 1024 * 1024).unwrap();
    let mut repo = TimelineStore::new();
    let (session, branch, _, copy) = session(&mut repo);
    let mut workspace = SessionWorkspace::default();
    let selection = workspace.select(&repo, branch, None).unwrap();
    let old = incoming_for(&mut repo, selection, copy, "old-observation");
    let reset = workspace
        .reset_actor_context(&mut repo, selection, copy, crate::timeline::EventId::new())
        .unwrap();
    let recent = incoming_for(&mut repo, selection, copy, "recent-observation");
    let archive = export_memory(&repo, session, &assets).unwrap();

    let mut imported = TimelineStore::new();
    import_memory(&mut imported, &archive, &assets).unwrap();
    let current = workspace
        .capture_actor_context(&imported, copy, None, Some(recent.draft.id))
        .unwrap();
    assert_eq!(current.admission().epoch(), reset.sequence);
    assert_eq!(current.messages(), [recent]);
    assert_eq!(
        workspace
            .capture_actor_context(&imported, copy, Some(old.sequence), Some(old.draft.id),)
            .unwrap()
            .messages(),
        [old],
    );
}

#[test]
fn actor_history_uses_exact_owner_across_instances_sessions_and_reset() {
    use crate::knowledge::history_retrieval::{
        HistorySearchConfig, HistorySearchStatus, search_actor_history,
    };
    use crate::timeline::{domain::ContextOwner, selection::SessionWorkspace};

    let mut repo = TimelineStore::default();
    let (_, branch, primary, copy) = session(&mut repo);
    let (_, foreign_branch, foreign_primary, foreign_copy) = session(&mut repo);
    let mut workspace = SessionWorkspace::default();
    let selected = workspace.select(&repo, branch, None).unwrap();
    let mut foreign_workspace = SessionWorkspace::default();
    let foreign_selected = foreign_workspace
        .select(&repo, foreign_branch, None)
        .unwrap();
    let fact = append_actor_conversation_message(
        &mut repo,
        branch,
        0,
        guard(selected.generation),
        message(copy, primary),
    )
    .unwrap();
    let foreign_fact = append_actor_conversation_message(
        &mut repo,
        foreign_branch,
        0,
        guard(foreign_selected.generation),
        message(foreign_copy, foreign_primary),
    )
    .unwrap();
    assert!(matches!(
        workspace.capture_actor_context(&repo, foreign_copy, None, None),
        Err(TimelineError::NotFound)
    ));
    let exact = workspace
        .capture_actor_context(&repo, copy, None, None)
        .unwrap();
    let other = workspace
        .capture_actor_context(&repo, primary, None, None)
        .unwrap();
    let foreign = foreign_workspace
        .capture_actor_context(&repo, foreign_copy, None, None)
        .unwrap();
    let search =
        |view| search_actor_history(view, "witnesses", HistorySearchConfig::default()).unwrap();
    let found = search(&exact);
    let not_witnessed = search(&other);
    let other_session = search(&foreign);
    assert_eq!(found.status, HistorySearchStatus::Selected);
    assert_eq!(found.hits.len(), 1);
    assert_eq!(found.hits[0].key.id, fact.draft.id.0.to_string());
    assert_eq!(found.hits[0].key.owner, ContextOwner::Actor(copy));
    assert_eq!(not_witnessed.status, HistorySearchStatus::EmptyCorpus);
    assert_eq!(
        not_witnessed.read_version.owner,
        ContextOwner::Actor(primary)
    );
    assert_eq!(
        other_session.hits[0].key.id,
        foreign_fact.draft.id.0.to_string()
    );
    assert_eq!(
        other_session.hits[0].key.owner,
        ContextOwner::Actor(foreign_copy)
    );
    assert_ne!(found.read_version, not_witnessed.read_version);
    assert_ne!(found.read_version, other_session.read_version);

    let reset = workspace
        .reset_actor_context(&mut repo, selected, copy, crate::identity::EventId::new())
        .unwrap();
    let latest = workspace
        .capture_actor_context(&repo, copy, None, None)
        .unwrap();
    let forgotten = search(&latest);
    assert_eq!(forgotten.status, HistorySearchStatus::EmptyCorpus);
    assert_eq!(forgotten.read_version.knowledge_epoch, reset.sequence);
    assert_ne!(found.read_version, forgotten.read_version);
    // A historical result describes its captured cutoff; it isn't authorized for
    // dispatch merely because the owner key still matches.
    assert_eq!(search(&exact).hits[0].key, found.hits[0].key);
}
