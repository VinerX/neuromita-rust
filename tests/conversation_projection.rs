#![cfg(feature = "sqlite-system")]

use neuromita::{
    api::ChatApi,
    app::{ApplicationConfig, ApplicationLifecycle, RuntimeLimits},
    character::CharacterId,
    generation::{GenerationProvider, ResponseGenerator, gemini::GeminiProvider},
    presentation::{
        ChatRoster, ChatScope, ConversationChange, ConversationError, ConversationPresenter,
        ConversationSnapshot, GroupAttemptId, GroupPhase, GroupTurn,
    },
    request::UserInput,
    timeline::{
        EventId,
        conversation::{ConversationMessage, ConversationSpeaker},
        domain::{EventDraft, EventKind, TimelineRepository},
        message_actions::MessageAction,
        storage::SqliteTimelineRepository,
    },
};
use std::{num::NonZeroUsize, sync::Arc};

struct Profile(std::path::PathBuf);
impl Drop for Profile {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn assert_shared(a: &ConversationSnapshot, b: &ConversationSnapshot) {
    assert_eq!(a.at, b.at);
    assert_eq!(a.selection, b.selection);
    assert!(Arc::ptr_eq(&a.messages, &b.messages));
    assert!(Arc::ptr_eq(&a.actionable_messages, &b.actionable_messages));
    assert!(Arc::ptr_eq(&a.participants, &b.participants));
    assert!(Arc::ptr_eq(&a.accepted_replies, &b.accepted_replies));
}

// Keep the pre-Cycle-019 set semantics as an independent roster oracle.
fn roster_oracle(
    roster: ChatRoster,
    message: &neuromita::timeline::domain::ProjectedMessage,
) -> bool {
    let Some(values) = message
        .fields
        .get("participants")
        .and_then(serde_json::Value::as_array)
    else {
        return false;
    };
    let actual: Option<std::collections::BTreeSet<_>> =
        values.iter().map(serde_json::Value::as_str).collect();
    let expected: std::collections::BTreeSet<_> = std::iter::once("player")
        .chain(roster.members().map(CharacterId::as_str))
        .collect();
    actual.is_some_and(|actual| actual == expected)
}

async fn assert_scope_oracle(
    p: &ConversationPresenter,
    scope: ChatScope,
    snapshot: &ConversationSnapshot,
) {
    let full = p.snapshot(scope.selection.character).await.unwrap();
    assert_eq!(snapshot.at, full.at);
    assert_eq!(snapshot.selection, full.selection);
    assert_eq!(snapshot.state, full.state);
    let mut expected: std::collections::HashSet<_> =
        full.actionable_messages.iter().copied().collect();
    if scope.roster.is_group() {
        expected.retain(|id| {
            snapshot
                .messages
                .iter()
                .any(|message| message.event_id == *id && roster_oracle(scope.roster, message))
        });
        for member in scope
            .roster
            .members()
            .filter(|member| *member != scope.selection.character)
        {
            let member = p.snapshot(member).await.unwrap();
            assert_eq!(snapshot.at, member.at);
            expected.retain(|id| member.actionable_messages.contains(id));
        }
    }
    assert_eq!(
        snapshot
            .actionable_messages
            .iter()
            .copied()
            .collect::<std::collections::HashSet<_>>(),
        expected
    );
}

static CORE_TEST_MUTEX: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn launcher_scope_projection_reuses_fence_and_fences_group_and_mutations() {
    let _serial = CORE_TEST_MUTEX.lock().await;
    let profile = Profile(std::env::temp_dir().join(format!(
        "neuromita-shared-snapshot-{}",
        uuid::Uuid::new_v4()
    )));
    let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
    let limit = NonZeroUsize::new(16).unwrap();
    let config = ApplicationConfig::persistent_unconfigured(
        ResponseGenerator::new([provider]).unwrap(),
        RuntimeLimits {
            request_queue: limit,
            discovery_buffer: limit,
            character_commands: limit,
            presenter_updates: limit,
            retained_finished: limit,
        },
        "127.0.0.1:0".parse().unwrap(),
        &profile.0,
    )
    .unwrap();
    let app = ApplicationLifecycle::start(config).await.unwrap();
    let api = app.presenter();
    let p = &api.conversation;
    let scope = api.selection.scope();
    let first = api
        .characters
        .observe(
            CharacterId::Crazy,
            UserInput::new("private crazy".into()).unwrap(),
        )
        .await
        .unwrap();
    let other = api
        .characters
        .observe(
            CharacterId::Kind,
            UserInput::new("private kind".into()).unwrap(),
        )
        .await
        .unwrap();
    let before = p.snapshot_scope(scope, None).await.unwrap();
    assert_scope_oracle(p, scope, &before).await;
    assert_eq!(before.messages.len(), 2);
    assert!(before.actionable_messages.contains(&first));
    assert!(!before.actionable_messages.contains(&other));
    for _ in 0..8 {
        assert_shared(&before, &p.snapshot_scope(scope, None).await.unwrap());
    }
    let volume = before.settings.values.voice.in_launcher;
    api.settings.voice.in_launcher.set(!volume).unwrap();
    let settings = p.snapshot_scope(scope, None).await.unwrap();
    assert_shared(&before, &settings);
    assert!(settings.settings.revision > before.settings.revision);
    assert_eq!(settings.settings.values.voice.in_launcher, !volume);

    let roster = ChatRoster::new([CharacterId::Crazy, CharacterId::Kind]).unwrap();
    let group = api
        .selection
        .select_roster(scope.selection, roster)
        .await
        .unwrap();
    let no_group_input = p.snapshot_scope(group, None).await.unwrap();
    assert_scope_oracle(p, group, &no_group_input).await;
    assert!(Arc::ptr_eq(&before.messages, &no_group_input.messages));
    assert!(Arc::ptr_eq(
        &before.participants,
        &no_group_input.participants
    ));
    assert!(!Arc::ptr_eq(
        &before.actionable_messages,
        &no_group_input.actionable_messages
    ));
    assert!(no_group_input.actionable_messages.is_empty());
    let mut message = ConversationMessage::new(
        "group-projection-fixture",
        ConversationSpeaker::Player,
        serde_json::json!("shared group input"),
        roster.members(),
    );
    message.audience = roster.audience(ConversationSpeaker::Player);
    let group_event = ChatApi::publish_conversation_message(message).unwrap();
    let group_snapshot = p.snapshot_scope(group, None).await.unwrap();
    assert_scope_oracle(p, group, &group_snapshot).await;
    assert_ne!(group_snapshot.at, before.at);
    assert!(!Arc::ptr_eq(&before.messages, &group_snapshot.messages));
    assert!(group_snapshot.actionable_messages.contains(&group_event));
    assert!(!group_snapshot.actionable_messages.contains(&first));
    assert!(!group_snapshot.actionable_messages.contains(&other));
    let turn = GroupTurn {
        attempt: GroupAttemptId::fresh(),
        scope: group,
        timeline: group_snapshot.selection,
        input: group_event,
        speaker: CharacterId::Crazy,
        request: None,
        phase: GroupPhase::Waiting,
        retryable: false,
    };
    let waiting = p.snapshot_scope(group, Some(turn.clone())).await.unwrap();
    assert_shared(&group_snapshot, &waiting);
    assert!(waiting.group.unwrap().turn.unwrap().busy());
    let running = p
        .snapshot_scope(
            group,
            Some(GroupTurn {
                phase: GroupPhase::Running,
                ..turn.clone()
            }),
        )
        .await
        .unwrap();
    assert_shared(&group_snapshot, &running);
    assert_eq!(
        running.group.unwrap().turn.unwrap().phase,
        GroupPhase::Running
    );
    let wrong = p
        .snapshot_scope(
            group,
            Some(GroupTurn {
                input: first,
                ..turn.clone()
            }),
        )
        .await
        .unwrap();
    assert!(wrong.group.unwrap().turn.is_none());
    let wrong = p
        .snapshot_scope(
            group,
            Some(GroupTurn {
                scope,
                ..turn.clone()
            }),
        )
        .await
        .unwrap();
    assert!(wrong.group.unwrap().turn.is_none());
    let fence = p.current_fence().unwrap();
    let stale = p
        .preview_scope_change(group, fence, ConversationChange::HideMessage(group_event))
        .await
        .unwrap();
    let mut replacement = ConversationMessage::new(
        "group-projection-new",
        ConversationSpeaker::Player,
        serde_json::json!("next shared input"),
        roster.members(),
    );
    replacement.audience = roster.audience(ConversationSpeaker::Player);
    let replacement = ChatApi::publish_conversation_message(replacement).unwrap();
    assert!(matches!(
        p.apply_change(stale),
        Err(ConversationError::StalePreview)
    ));
    let next = p.snapshot_scope(group, Some(turn)).await.unwrap();
    assert!(next.group.as_ref().unwrap().turn.is_none());
    assert!(next.actionable_messages.contains(&replacement));
    assert!(next.actionable_messages.contains(&group_event));
    assert!(!Arc::ptr_eq(&group_snapshot.messages, &next.messages));
    let preview = p
        .preview_scope_change(
            group,
            p.current_fence().unwrap(),
            ConversationChange::HideMessage(group_event),
        )
        .await
        .unwrap();
    p.apply_change(preview).unwrap();
    let hidden = p.snapshot_scope(group, None).await.unwrap();
    assert_scope_oracle(p, group, &hidden).await;
    assert!(!hidden.messages.iter().any(|m| m.event_id == group_event));
    assert!(!hidden.actionable_messages.contains(&group_event));
    assert!(!Arc::ptr_eq(&next.messages, &hidden.messages));
    assert!(
        next.messages.iter().any(|m| m.event_id == group_event),
        "prior snapshot must remain immutable"
    );
    assert_shared(&hidden, &p.snapshot_scope(group, None).await.unwrap());
    let prior_timeline = hidden.selection;
    let old_turn = GroupTurn {
        attempt: GroupAttemptId::fresh(),
        scope: group,
        timeline: prior_timeline,
        input: replacement,
        speaker: CharacterId::Crazy,
        request: None,
        phase: GroupPhase::Waiting,
        retryable: false,
    };
    assert!(
        p.snapshot_scope(group, Some(old_turn.clone()))
            .await
            .unwrap()
            .group
            .unwrap()
            .turn
            .is_some()
    );
    let reselected_timeline = app
        .select_timeline_branch(prior_timeline.branch_id, prior_timeline)
        .unwrap();
    assert!(reselected_timeline.generation > prior_timeline.generation);
    let reselected = p.snapshot_scope(group, Some(old_turn)).await.unwrap();
    assert_scope_oracle(p, group, &reselected).await;
    assert_eq!(reselected.at, hidden.at);
    assert_eq!(reselected.selection, reselected_timeline);
    assert!(Arc::ptr_eq(&hidden.messages, &reselected.messages));
    assert!(!Arc::ptr_eq(
        &hidden.actionable_messages,
        &reselected.actionable_messages
    ));
    assert!(reselected.group.unwrap().turn.is_none());
    let selected = api
        .selection
        .select(group.selection, CharacterId::Kind)
        .await
        .unwrap();
    let kind = p.snapshot_scope(api.selection.scope(), None).await.unwrap();
    assert_scope_oracle(p, api.selection.scope(), &kind).await;
    assert_eq!(kind.character, selected.character);
    assert!(Arc::ptr_eq(&hidden.messages, &kind.messages));
    assert!(!kind.actionable_messages.contains(&first));
    assert!(kind.actionable_messages.contains(&other));
    let private = p.snapshot(CharacterId::Kind).await.unwrap();
    assert!(!private.messages.iter().any(|m| m.event_id == first));
    let kind_scope = api.selection.scope();
    let character = CharacterId::Kind;
    app.change_message(
        app.timeline_selection(),
        character,
        EventId::new(),
        MessageAction::Hide {
            targets: vec![other],
        },
    )
    .unwrap();
    let hidden_private = p.snapshot_scope(kind_scope, None).await.unwrap();
    assert_scope_oracle(p, kind_scope, &hidden_private).await;
    assert!(!hidden_private.actionable_messages.contains(&other));
    app.change_message(
        app.timeline_selection(),
        character,
        EventId::new(),
        MessageAction::Restore { target: other },
    )
    .unwrap();
    let restored = p.snapshot_scope(kind_scope, None).await.unwrap();
    assert_scope_oracle(p, kind_scope, &restored).await;
    assert!(restored.actionable_messages.contains(&other));
    app.change_message(
        app.timeline_selection(),
        character,
        EventId::new(),
        MessageAction::Revise {
            target: other,
            changes: [("content".into(), serde_json::json!("revised private"))]
                .into_iter()
                .collect(),
        },
    )
    .unwrap();
    let revised = p.snapshot_scope(kind_scope, None).await.unwrap();
    assert_scope_oracle(p, kind_scope, &revised).await;
    assert_eq!(
        revised
            .messages
            .iter()
            .find(|m| m.event_id == other)
            .unwrap()
            .content,
        "revised private"
    );
    let mut external = SqliteTimelineRepository::open(profile.0.join("timeline.sqlite3")).unwrap();
    for (event_kind, id, expected) in [
        (EventKind::CharacterKnowledgeForgotten, other, false),
        (EventKind::CharacterKnowledgeRevealed, other, true),
        (EventKind::CharacterKnowledgeRevealed, first, true),
    ] {
        let branch = app.timeline_selection().branch_id;
        let mut draft = EventDraft::new(event_kind);
        draft.observers.insert(character);
        draft
            .payload
            .insert("event_ids".into(), serde_json::json!([id.0.to_string()]));
        external
            .append(
                branch,
                external.branch(branch).unwrap().head_sequence,
                &format!("oracle:{}", draft.id.0),
                serde_json::json!({}),
                vec![draft],
            )
            .unwrap();
        let snapshot = p.snapshot_scope(kind_scope, None).await.unwrap();
        assert_scope_oracle(p, kind_scope, &snapshot).await;
        assert_eq!(snapshot.actionable_messages.contains(&id), expected);
    }
    app.reset_character_context(app.timeline_selection(), character, EventId::new())
        .unwrap();
    let reset = p.snapshot_scope(kind_scope, None).await.unwrap();
    assert_scope_oracle(p, kind_scope, &reset).await;
    assert!(reset.actionable_messages.is_empty());
    assert!(reset.messages.iter().any(|m| m.event_id == first));
    println!(
        "shared scope and full oracle: unchanged fence, fresh settings, group state/intersection, stale preview, hide/restore/revise, forget/reveal/reset, immutable old projection; PASS"
    );
    app.shutdown().await.unwrap();
}

fn append_external(
    repo: &mut SqliteTimelineRepository,
    branch: neuromita::timeline::domain::BranchId,
    drafts: Vec<EventDraft>,
) {
    let head = repo.branch(branch).unwrap().head_sequence;
    repo.append(
        branch,
        head,
        &format!("projection-oracle:{}", uuid::Uuid::new_v4()),
        serde_json::json!({}),
        drafts,
    )
    .unwrap();
}

async fn durable_oracle(
    p: &ConversationPresenter,
    scope: ChatScope,
    repo: &SqliteTimelineRepository,
) -> ConversationSnapshot {
    use neuromita::timeline::domain::{MessageRole, character_messages};
    let snapshot = p.snapshot_scope(scope, None).await.unwrap();
    let facts = repo.world(snapshot.selection.branch_id).unwrap();
    assert_eq!(snapshot.at.through, facts.last().map_or(0, |f| f.sequence));
    // Independent full, in-memory knowledge oracle (not the SQLite view_after
    // path). For launcher chronology every fact is direct and knowledge controls
    // do not apply. Role is determined by the canonical kind, not observer.
    let launcher_facts: Vec<_> = facts
        .iter()
        .filter(|fact| {
            !matches!(
                fact.draft.kind,
                EventKind::CharacterContextReset
                    | EventKind::CharacterKnowledgeForgotten
                    | EventKind::CharacterKnowledgeRevealed
            )
        })
        .cloned()
        .map(|mut fact| {
            fact.draft.observers.insert(CharacterId::Crazy);
            fact
        })
        .collect();
    let expected: Vec<_> = character_messages(&launcher_facts, CharacterId::Crazy)
        .into_iter()
        .map(|mut row| {
            if row.kind == EventKind::CharacterMessage {
                row.role = MessageRole::Assistant;
            }
            row
        })
        .collect();
    assert_eq!(
        snapshot
            .messages
            .iter()
            .map(Arc::as_ref)
            .collect::<Vec<_>>(),
        expected.iter().collect::<Vec<_>>()
    );
    assert_eq!(
        snapshot
            .messages
            .iter()
            .rev()
            .map(Arc::as_ref)
            .collect::<Vec<_>>(),
        expected.iter().rev().collect::<Vec<_>>()
    );
    for (rank, row) in expected.iter().enumerate() {
        assert_eq!(snapshot.messages.get(rank).map(Arc::as_ref), Some(row));
        assert_eq!(
            snapshot
                .messages
                .iter_from(rank)
                .map(Arc::as_ref)
                .collect::<Vec<_>>(),
            expected[rank..].iter().collect::<Vec<_>>()
        );
    }
    assert!(snapshot.messages.get(expected.len()).is_none());
    let mut eligible: std::collections::HashSet<_> = if scope.roster.is_group() {
        expected
            .iter()
            .filter(|m| roster_oracle(scope.roster, m))
            .map(|m| m.event_id)
            .collect()
    } else {
        character_messages(&facts, scope.selection.character)
            .into_iter()
            .map(|m| m.event_id)
            .collect()
    };
    if scope.roster.is_group() {
        for member in scope.roster.members() {
            let known: std::collections::HashSet<_> = character_messages(&facts, member)
                .into_iter()
                .map(|m| m.event_id)
                .collect();
            eligible.retain(|id| known.contains(id));
        }
    }
    assert_eq!(
        snapshot
            .actionable_messages
            .iter()
            .copied()
            .collect::<std::collections::HashSet<_>>(),
        eligible
    );
    assert_scope_oracle(p, scope, &snapshot).await;
    if scope.roster.is_group() {
        let last = expected
            .iter()
            .rev()
            .find(|row| row.role == MessageRole::User && roster_oracle(scope.roster, row))
            .map(|row| row.event_id);
        for candidate in last
            .into_iter()
            .chain(std::iter::once(EventId::new()))
            .chain(expected.first().map(|row| row.event_id))
        {
            let turn = GroupTurn {
                attempt: GroupAttemptId::fresh(),
                scope,
                timeline: snapshot.selection,
                input: candidate,
                speaker: scope.selection.character,
                request: None,
                phase: GroupPhase::Waiting,
                retryable: false,
            };
            let observed = p.snapshot_scope(scope, Some(turn)).await.unwrap();
            assert_eq!(
                observed.group.unwrap().turn.is_some(),
                Some(candidate) == last
            );
        }
    }
    snapshot
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn launcher_incremental_prefix_matches_full_replay_across_effects_knowledge_and_forks() {
    let _serial = CORE_TEST_MUTEX.lock().await;
    use neuromita::{
        character::{
            AcceptedReplyEffect,
            state::{CharacterBehavior, CharacterStateDelta},
        },
        timeline::domain::{BranchId, CausalLink, CausalRelation},
    };
    use serde_json::json;
    let profile = Profile(
        std::env::temp_dir().join(format!("neuromita-prefix-oracle-{}", uuid::Uuid::new_v4())),
    );
    let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
    let limit = NonZeroUsize::new(16).unwrap();
    let config = ApplicationConfig::persistent_unconfigured(
        ResponseGenerator::new([provider]).unwrap(),
        RuntimeLimits {
            request_queue: limit,
            discovery_buffer: limit,
            character_commands: limit,
            presenter_updates: limit,
            retained_finished: limit,
        },
        "127.0.0.1:0".parse().unwrap(),
        &profile.0,
    )
    .unwrap();
    let app = ApplicationLifecycle::start(config).await.unwrap();
    let api = app.presenter();
    let p = &api.conversation;
    let crazy = CharacterId::Crazy;
    let kind = CharacterId::Kind;
    let roster = ChatRoster::new([crazy, kind]).unwrap();
    let scope = api
        .selection
        .select_roster(api.selection.scope().selection, roster)
        .await
        .unwrap();
    let mut external = SqliteTimelineRepository::open(profile.0.join("timeline.sqlite3")).unwrap();
    let parent = app.timeline_selection().branch_id;
    let empty = durable_oracle(p, scope, &external).await;
    assert!(empty.messages.is_empty());
    let make_input = |text: &str| {
        let mut draft = EventDraft::new(EventKind::PlayerMessage);
        draft.actor = Some("player".into());
        draft.observers.extend([crazy, kind]);
        draft.payload.insert(
            "message".into(),
            json!({"content":text,"participants":["player",crazy.as_str(),kind.as_str()]}),
        );
        draft
    };
    let source = make_input("common input");
    let source_id = source.id;
    append_external(&mut external, parent, vec![source]);
    let input = durable_oracle(p, scope, &external).await;
    let members = roster.audience(ConversationSpeaker::Player).participants;
    assert_eq!(input.participants.get(&source_id), Some(&members));
    let make_reply = |who: CharacterId, text: &str, explicit_participants: bool| {
        let mut draft = EventDraft::new(EventKind::CharacterMessage);
        draft.actor = Some(who.to_string());
        draft.observers.extend([crazy, kind]);
        draft
            .payload
            .insert("request_id".into(), json!(uuid::Uuid::new_v4()));
        draft.payload.insert("reply_to".into(), json!(source_id.0));
        let mut message = json!({"content":text});
        if explicit_participants {
            message["participants"] = json!(["player", crazy.as_str(), kind.as_str()]);
        }
        draft.payload.insert("message".into(), message);
        draft.links.push(CausalLink {
            relation: CausalRelation::ReplyTo,
            event_id: source_id,
        });
        draft
    };
    let effect = |who: CharacterId, reply: Option<EventId>, state: CharacterBehavior| {
        let mut draft = EventDraft::new(EventKind::CharacterStateChanged);
        draft.actor = Some(who.to_string());
        draft.observers.insert(who);
        draft
            .payload
            .insert("state".into(), serde_json::to_value(state).unwrap());
        if let Some(event_id) = reply {
            draft.links.push(CausalLink {
                relation: CausalRelation::CausedBy,
                event_id,
            });
        }
        draft
    };
    let baseline_state = CharacterBehavior {
        attitude: 63.0,
        boredom: 9.0,
        stress: 5.0,
    };
    append_external(
        &mut external,
        parent,
        vec![effect(crazy, None, baseline_state)],
    );
    let no_message = durable_oracle(p, scope, &external).await;
    assert!(Arc::ptr_eq(&input.messages[0], &no_message.messages[0]));
    assert!(input.messages.structural_prefix_of(&no_message.messages));
    assert!(Arc::ptr_eq(&input.participants, &no_message.participants));
    let reply = make_reply(crazy, "accepted one", true);
    let reply_id = reply.id;
    let new_state = CharacterBehavior {
        attitude: 66.0,
        boredom: 8.0,
        stress: 7.0,
    };
    let mut result = EventDraft::new(EventKind::ReminderToolResult);
    result.actor = Some(crazy.to_string());
    result.observers.insert(crazy);
    result
        .payload
        .insert("content".into(), json!("effect result"));
    result.links.push(CausalLink {
        relation: CausalRelation::CausedBy,
        event_id: reply_id,
    });
    append_external(
        &mut external,
        parent,
        vec![reply, effect(crazy, Some(reply_id), new_state), result],
    );
    let first = durable_oracle(p, scope, &external).await;
    assert!(Arc::ptr_eq(&input.messages[0], &first.messages[0]));
    assert!(input.messages.structural_prefix_of(&first.messages));
    assert!(!first.messages.structural_prefix_of(&input.messages));
    let details = &first.accepted_replies[&reply_id];
    assert_eq!(
        details.state_change,
        Some(CharacterStateDelta {
            attitude: 3.0,
            boredom: -1.0,
            stress: 2.0
        })
    );
    assert_eq!(
        details.effects,
        vec![AcceptedReplyEffect::ReminderToolResult(
            "effect result".into()
        )]
    );
    assert_eq!(
        *first.accepted_replies,
        *p.snapshot(crazy).await.unwrap().accepted_replies
    );
    let reply = make_reply(kind, "accepted two", false);
    let second_id = reply.id;
    append_external(
        &mut external,
        parent,
        vec![
            reply,
            effect(
                kind,
                Some(second_id),
                CharacterBehavior {
                    attitude: 59.0,
                    boredom: 12.0,
                    stress: 4.0,
                },
            ),
        ],
    );
    let two = durable_oracle(p, scope, &external).await;
    assert_eq!(two.participants.get(&second_id), Some(&members));
    assert_eq!(
        two.accepted_replies[&second_id].state_change,
        Some(CharacterStateDelta {
            attitude: -1.0,
            boredom: 2.0,
            stress: -1.0
        })
    );
    for who in [crazy, kind] {
        let full = p.snapshot(who).await.unwrap();
        for (id, details) in full.accepted_replies.iter() {
            assert_eq!(two.accepted_replies.get(id), Some(details));
        }
    }
    let mut checkpoint = EventDraft::new(EventKind::Checkpoint);
    checkpoint.payload.insert("snapshot".into(), json!({}));
    let checkpoint_id = checkpoint.id;
    append_external(&mut external, parent, vec![checkpoint]);
    let at_fork = durable_oracle(p, scope, &external).await;
    let mut revise = EventDraft::new(EventKind::MessageRevised);
    revise.observers.extend([crazy, kind]);
    revise.payload.insert("event_id".into(), json!(reply_id.0));
    revise
        .payload
        .insert("message".into(), json!({"content":"revised one"}));
    append_external(&mut external, parent, vec![revise]);
    let revised = durable_oracle(p, scope, &external).await;
    let row = |s: &ConversationSnapshot, id| {
        s.messages
            .iter()
            .find(|m| m.event_id == id)
            .unwrap()
            .clone()
    };
    assert!(!Arc::ptr_eq(&row(&two, reply_id), &row(&revised, reply_id)));
    assert!(Arc::ptr_eq(
        &row(&two, source_id),
        &row(&revised, source_id)
    ));
    assert!(Arc::ptr_eq(
        &row(&two, second_id),
        &row(&revised, second_id)
    ));
    assert_eq!(row(&two, reply_id).content, "accepted one");
    assert_eq!(row(&revised, reply_id).content, "revised one");
    assert!(two.messages.structural_prefix_of(&revised.messages));
    assert!(revised.messages.structural_prefix_of(&two.messages));
    // Canonical revisions may change nested participant fields as well as
    // content. The launcher marker records the original audience, whereas
    // roster membership has always used the current projected fields.
    let mut change_roster = EventDraft::new(EventKind::MessageRevised);
    change_roster.observers.extend([crazy, kind]);
    change_roster
        .payload
        .insert("event_id".into(), json!(reply_id.0));
    change_roster.payload.insert(
        "message".into(),
        json!({"content":"private revision","participants":["player",crazy.as_str()]}),
    );
    append_external(&mut external, parent, vec![change_roster]);
    let private = durable_oracle(p, scope, &external).await;
    assert!(!private.actionable_messages.contains(&reply_id));
    assert_eq!(private.participants.get(&reply_id), Some(&members));
    assert_eq!(
        private.accepted_replies[&reply_id],
        revised.accepted_replies[&reply_id]
    );
    assert!(revised.actionable_messages.contains(&reply_id));
    let mut restore_roster = EventDraft::new(EventKind::MessageRevised);
    restore_roster.observers.extend([crazy, kind]);
    restore_roster
        .payload
        .insert("event_id".into(), json!(reply_id.0));
    restore_roster.payload.insert("message".into(),json!({"content":"revised one","participants":[kind.as_str(),"player",crazy.as_str(),crazy.as_str()]}));
    append_external(&mut external, parent, vec![restore_roster]);
    let revised = durable_oracle(p, scope, &external).await;
    assert!(revised.actionable_messages.contains(&reply_id));
    let mut hide = EventDraft::new(EventKind::MessageHidden);
    hide.observers.extend([crazy, kind]);
    hide.payload.insert("event_ids".into(), json!([reply_id.0]));
    append_external(&mut external, parent, vec![hide]);
    let hidden = durable_oracle(p, scope, &external).await;
    assert!(!hidden.accepted_replies.contains_key(&reply_id));
    assert!(!revised.messages.structural_prefix_of(&hidden.messages));
    assert!(!hidden.messages.structural_prefix_of(&revised.messages));
    assert_eq!(hidden.participants.get(&reply_id), Some(&members));
    // A later effect on a hidden reply is retained for restore. A foreign
    // actor's effect and a multiple-cause effect must not be disclosed on it.
    let mut ambiguous = effect(
        crazy,
        Some(reply_id),
        CharacterBehavior {
            attitude: 67.0,
            boredom: 8.0,
            stress: 7.0,
        },
    );
    ambiguous.links.push(CausalLink {
        relation: CausalRelation::CausedBy,
        event_id: second_id,
    });
    let late_effect = effect(
        crazy,
        Some(reply_id),
        CharacterBehavior {
            attitude: 69.0,
            boredom: 7.0,
            stress: 7.0,
        },
    );
    let foreign_effect = effect(
        kind,
        Some(reply_id),
        CharacterBehavior {
            attitude: 58.0,
            boredom: 12.0,
            stress: 4.0,
        },
    );
    append_external(
        &mut external,
        parent,
        vec![ambiguous, late_effect, foreign_effect],
    );
    let hidden_with_effect = durable_oracle(p, scope, &external).await;
    assert!(!hidden_with_effect.accepted_replies.contains_key(&reply_id));
    let mut restore = EventDraft::new(EventKind::MessageRestored);
    restore.observers.extend([crazy, kind]);
    restore.payload.insert("event_id".into(), json!(reply_id.0));
    append_external(&mut external, parent, vec![restore]);
    let restored = durable_oracle(p, scope, &external).await;
    assert_eq!(
        restored.accepted_replies[&reply_id].state_change,
        Some(CharacterStateDelta {
            attitude: 5.0,
            boredom: -2.0,
            stress: 2.0
        })
    );
    assert_eq!(
        restored.accepted_replies[&reply_id].effects,
        revised.accepted_replies[&reply_id].effects
    );
    assert_eq!(
        restored.accepted_replies[&second_id],
        revised.accepted_replies[&second_id]
    );
    assert!(Arc::ptr_eq(
        &row(&restored, reply_id),
        &row(&revised, reply_id)
    ));
    assert!(restored.messages.structural_prefix_of(&revised.messages));
    assert!(!hidden.messages.structural_prefix_of(&restored.messages));
    // Reveal of an already known fact changes learned order. Forgetting a
    // presentation action can also retroactively change visible identities.
    for event_kind in [
        EventKind::CharacterKnowledgeForgotten,
        EventKind::CharacterKnowledgeRevealed,
        EventKind::CharacterKnowledgeRevealed,
    ] {
        let mut draft = EventDraft::new(event_kind);
        draft.observers.insert(crazy);
        draft
            .payload
            .insert("event_ids".into(), json!([reply_id.0]));
        append_external(&mut external, parent, vec![draft]);
        let snapshot = durable_oracle(p, scope, &external).await;
        assert_eq!(*snapshot.accepted_replies, *restored.accepted_replies);
        assert_eq!(
            snapshot.actionable_messages.contains(&reply_id),
            event_kind != EventKind::CharacterKnowledgeForgotten
        );
    }
    let mut reset = EventDraft::new(EventKind::CharacterContextReset);
    reset.observers.insert(crazy);
    append_external(&mut external, parent, vec![reset]);
    let reset = durable_oracle(p, scope, &external).await;
    assert!(reset.actionable_messages.is_empty());
    assert_eq!(*reset.accepted_replies, *restored.accepted_replies);
    let late = make_input("parent future");
    let late_id = late.id;
    append_external(&mut external, parent, vec![late]);
    let before_hide = durable_oracle(p, scope, &external).await;
    assert!(
        before_hide
            .messages
            .iter()
            .any(|row| row.event_id == late_id)
    );
    // Remove the latest visible group input: the roster input index must fall
    // back to the earlier one even though one observer has reset its context.
    let mut hide_latest = EventDraft::new(EventKind::MessageHidden);
    hide_latest.observers.extend([crazy, kind]);
    hide_latest
        .payload
        .insert("event_ids".into(), json!([late_id.0]));
    append_external(&mut external, parent, vec![hide_latest]);
    let earlier = durable_oracle(p, scope, &external).await;
    assert!(!earlier.messages.iter().any(|row| row.event_id == late_id));
    let mut restore_latest = EventDraft::new(EventKind::MessageRestored);
    restore_latest.observers.extend([crazy, kind]);
    restore_latest
        .payload
        .insert("event_id".into(), json!(late_id.0));
    append_external(&mut external, parent, vec![restore_latest]);
    let parent_final = durable_oracle(p, scope, &external).await;
    assert!(
        parent_final
            .messages
            .iter()
            .any(|row| row.event_id == late_id)
    );
    let child = BranchId::new();
    external.fork(parent, checkpoint_id, child).unwrap();
    app.select_timeline_branch(child, app.timeline_selection())
        .unwrap();
    let inherited = durable_oracle(p, scope, &external).await;
    assert_eq!(*inherited.messages, *at_fork.messages);
    assert!(inherited.messages.structural_prefix_of(&at_fork.messages));
    assert_eq!(*inherited.accepted_replies, *at_fork.accepted_replies);
    assert_eq!(*inherited.participants, *at_fork.participants);
    assert_eq!(*inherited.actionable_messages, *at_fork.actionable_messages);
    assert!(!inherited.messages.iter().any(|m| m.event_id == late_id));
    let alternative = make_input("child future");
    let alternative_id = alternative.id;
    append_external(&mut external, child, vec![alternative]);
    let child_final = durable_oracle(p, scope, &external).await;
    assert!(
        child_final
            .messages
            .iter()
            .any(|m| m.event_id == alternative_id)
    );
    assert!(
        !parent_final
            .messages
            .structural_prefix_of(&child_final.messages)
    );
    assert!(
        inherited
            .messages
            .structural_prefix_of(&child_final.messages)
    );
    app.select_timeline_branch(parent, app.timeline_selection())
        .unwrap();
    let parent_again = durable_oracle(p, scope, &external).await;
    assert_eq!(*parent_again.messages, *parent_final.messages);
    assert_eq!(
        *parent_again.accepted_replies,
        *parent_final.accepted_replies
    );
    assert_eq!(*parent_again.participants, *parent_final.participants);
    assert_eq!(
        *parent_again.actionable_messages,
        *parent_final.actionable_messages
    );
    assert!(
        !parent_again
            .messages
            .iter()
            .any(|m| m.event_id == alternative_id)
    );
    app.select_timeline_branch(child, app.timeline_selection())
        .unwrap();
    let child_again = durable_oracle(p, scope, &external).await;
    assert_eq!(*child_again.messages, *child_final.messages);
    assert_eq!(*child_again.accepted_replies, *child_final.accepted_replies);
    assert_eq!(*child_again.participants, *child_final.participants);
    assert_eq!(
        *child_again.actionable_messages,
        *child_final.actionable_messages
    );
    assert!(empty.messages.is_empty());
    app.shutdown().await.unwrap();
}
