//! The same publication contract must hold for the transient repository,
//! including a maximum-size roster and independently rebuilt visibility sets.
use neuromita::{
    app::{ApplicationConfig, ApplicationLifecycle, RuntimeLimits},
    character::CharacterId,
    generation::{
        GenerationPreset, GenerationProvider, ProviderTemplate, ResponseGenerator,
        gemini::{GeminiProvider, GeminiTemplate, GenerationSettings},
    },
    presentation::{
        ChatRoster, ChatScope, ConversationChange, ConversationError, ConversationPresenter,
        ConversationSnapshot, GroupAttemptId, GroupPhase, GroupTurn,
    },
    timeline::{
        EventId,
        conversation::{ConversationMessage, ConversationSpeaker},
        domain::{MessageRole, ProjectedMessage},
        message_actions::MessageAction,
    },
};
use serde_json::json;
use std::{
    collections::{BTreeSet, HashSet},
    num::NonZeroUsize,
    sync::Arc,
    time::Duration,
};

fn configuration() -> ApplicationConfig {
    let preset = GenerationPreset::new(ProviderTemplate::Gemini(
        GeminiTemplate::google(
            "fixture",
            "unused",
            GenerationSettings::new(0.5, 128, Duration::from_secs(5)).unwrap(),
        )
        .unwrap(),
    ));
    let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
    let limit = NonZeroUsize::new(16).unwrap();
    ApplicationConfig::minimal(
        preset,
        ResponseGenerator::new([provider]).unwrap(),
        RuntimeLimits {
            request_queue: limit,
            discovery_buffer: limit,
            character_commands: limit,
            presenter_updates: limit,
            retained_finished: limit,
        },
        "127.0.0.1:0".parse().unwrap(),
    )
}

fn matches_old(roster: ChatRoster, row: &ProjectedMessage) -> bool {
    let Some(values) = row
        .fields
        .get("participants")
        .and_then(serde_json::Value::as_array)
    else {
        return false;
    };
    let actual: Option<BTreeSet<_>> = values.iter().map(serde_json::Value::as_str).collect();
    let expected: BTreeSet<_> = std::iter::once("player")
        .chain(roster.members().map(CharacterId::as_str))
        .collect();
    actual.is_some_and(|values| values == expected)
}

async fn oracle(p: &ConversationPresenter, scope: ChatScope) -> ConversationSnapshot {
    let snapshot = p.snapshot_scope(scope, None).await.unwrap();
    let mut expected: HashSet<_> = snapshot
        .messages
        .iter()
        .filter(|row| matches_old(scope.roster, row))
        .map(|row| row.event_id)
        .collect();
    for member in scope.roster.members() {
        let full = p.snapshot(member).await.unwrap();
        assert_eq!(snapshot.at, full.at);
        expected.retain(|id| full.actionable_messages.contains(id));
    }
    assert_eq!(
        snapshot
            .actionable_messages
            .iter()
            .copied()
            .collect::<HashSet<_>>(),
        expected
    );
    let last = snapshot
        .messages
        .iter()
        .rev()
        .find(|row| row.role == MessageRole::User && matches_old(scope.roster, row))
        .map(|row| row.event_id);
    for input in last.into_iter().chain(std::iter::once(EventId::new())) {
        let turn = GroupTurn {
            attempt: GroupAttemptId::fresh(),
            scope,
            timeline: snapshot.selection,
            input,
            speaker: scope.selection.character,
            request: None,
            phase: GroupPhase::Waiting,
            retryable: false,
        };
        let current = p.snapshot_scope(scope, Some(turn)).await.unwrap();
        assert!(Arc::ptr_eq(&snapshot.messages, &current.messages));
        assert!(Arc::ptr_eq(
            &snapshot.actionable_messages,
            &current.actionable_messages
        ));
        assert_eq!(current.group.unwrap().turn.is_some(), Some(input) == last);
    }
    snapshot
}

fn publish(app: &ApplicationLifecycle, roster: ChatRoster, ordinal: usize) -> EventId {
    let mut message = ConversationMessage::new(
        format!("transient-projection-{ordinal}"),
        ConversationSpeaker::Player,
        json!(format!("message {ordinal}")),
        roster.members(),
    );
    message.audience = roster.audience(ConversationSpeaker::Player);
    app.publish_conversation_message(app.timeline_selection(), message)
        .unwrap()
        .draft
        .id
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn transient_roster_intersection_matches_full_views_through_mutations_and_switches() {
    let app = ApplicationLifecycle::start(configuration()).await.unwrap();
    let api = app.presenter();
    let p = &api.conversation;
    let all = ChatRoster::new(CharacterId::ALL).unwrap();
    let pair = ChatRoster::new([CharacterId::Crazy, CharacterId::Kind]).unwrap();
    let triple =
        ChatRoster::new([CharacterId::Crazy, CharacterId::Kind, CharacterId::Cappie]).unwrap();
    let rosters = [all, pair, triple];
    let mut scope = api
        .selection
        .select_roster(api.selection.scope().selection, all)
        .await
        .unwrap();
    let mut ids = Vec::new();
    for ordinal in 0..96 {
        ids.push(publish(&app, rosters[ordinal % 3], ordinal));
    }
    let initial = oracle(p, scope).await;
    assert_eq!(initial.messages.len(), 96);
    assert_eq!(initial.actionable_messages.len(), 32);
    for roster in [pair, triple, all, pair, all] {
        scope = api
            .selection
            .select_roster(scope.selection, roster)
            .await
            .unwrap();
        assert_eq!(oracle(p, scope).await.actionable_messages.len(), 32);
    }
    // Compare the allocation-free classifier to the previous exact set rule
    // for every supported roster, including malformed and duplicate members.
    let mut fixture = initial.messages[0].as_ref().clone();
    for values in [
        json!(["player", "Crazy", "Kind"]),
        json!(["Kind", "Crazy", "player", "Crazy"]),
        json!(["player", "crazy"]),
        json!(["player", 3]),
        json!(["Crazy", "Kind"]),
        json!(["player"]),
        json!(null),
    ] {
        fixture.fields.insert("participants".into(), values);
        for mask in 1..(1 << CharacterId::ALL.len()) {
            let roster = ChatRoster::new(
                CharacterId::ALL
                    .into_iter()
                    .enumerate()
                    .filter(|(index, _)| mask & (1 << index) != 0)
                    .map(|(_, id)| id),
            )
            .unwrap();
            assert_eq!(
                roster.matches_message(&fixture),
                matches_old(roster, &fixture)
            );
        }
    }
    let latest = ids[93];
    let preview = p
        .preview_scope_change(
            scope,
            p.current_fence().unwrap(),
            ConversationChange::HideMessage(latest),
        )
        .await
        .unwrap();
    p.apply_change(preview).unwrap();
    let hidden = oracle(p, scope).await;
    assert_eq!(hidden.actionable_messages.len(), 31);
    assert!(!hidden.messages.iter().any(|row| row.event_id == latest));
    assert!(initial.actionable_messages.contains(&latest));
    // A restore witnessed by only one observer republishes the row globally,
    // but does not restore the intersection for the other eight participants.
    app.change_message(
        app.timeline_selection(),
        CharacterId::Crazy,
        EventId::new(),
        MessageAction::Restore { target: latest },
    )
    .unwrap();
    let restored = oracle(p, scope).await;
    assert!(restored.messages.iter().any(|row| row.event_id == latest));
    assert!(!restored.actionable_messages.contains(&latest));
    let original = ids[0];
    let preview = p
        .preview_scope_change(
            scope,
            p.current_fence().unwrap(),
            ConversationChange::ReviseMessage(original, "revised".into()),
        )
        .await
        .unwrap();
    p.apply_change(preview).unwrap();
    let revised = oracle(p, scope).await;
    assert_eq!(
        revised
            .messages
            .iter()
            .find(|row| row.event_id == original)
            .unwrap()
            .content,
        "revised"
    );
    assert_eq!(initial.messages[0].content, "message 0");
    let stale = p
        .preview_scope_change(
            scope,
            p.current_fence().unwrap(),
            ConversationChange::ClearMessages,
        )
        .await
        .unwrap();
    app.reset_character_context(app.timeline_selection(), CharacterId::Kind, EventId::new())
        .unwrap();
    assert!(matches!(
        p.apply_change(stale),
        Err(ConversationError::StalePreview)
    ));
    let reset = oracle(p, scope).await;
    assert!(reset.actionable_messages.is_empty());
    assert_eq!(reset.messages.len(), 96);
    let fresh = publish(&app, all, 96);
    let next = oracle(p, scope).await;
    assert_eq!(next.actionable_messages.len(), 1);
    assert!(next.actionable_messages.contains(&fresh));
    assert!(initial.actionable_messages.len() == 32 && initial.messages.len() == 96);
    println!(
        "transient maximum 9-character roster: 96 mixed messages, five roster switches, 3577 classifier comparisons, hide/partial restore/revise/reset/stale preview; PASS"
    );
    app.shutdown().await.unwrap();
}

#[test]
fn standalone_ranked_snapshot_retains_subjective_order_and_old_versions() {
    use neuromita::timeline::{
        EventId, MessageHistory,
        domain::{EventKind, MessageRole, ProjectedMessage},
    };
    let rows: Vec<_> = [9, 2, 7, 1]
        .into_iter()
        .enumerate()
        .map(|(i, sequence)| {
            Arc::new(ProjectedMessage {
                diagnostic_request_id: None,
                event_id: EventId(uuid::Uuid::from_u128(i as u128 + 1)),
                request_id: None,
                kind: EventKind::PlayerMessage,
                message_id: i.to_string(),
                external_message_id: None,
                sequence,
                learned_at: i as u64,
                occurred_at_unix_ms: 0,
                role: MessageRole::User,
                speaker: None,
                content: format!("message {i}"),
                fields: Default::default(),
            })
        })
        .collect();
    let old: MessageHistory = rows.iter().cloned().collect();
    let mut new = old.clone();
    let mut extra = rows[0].as_ref().clone();
    extra.event_id = EventId::new();
    extra.sequence = 0;
    new.push(Arc::new(extra));
    assert!(old.structural_prefix_of(&new));
    assert_eq!(
        old.iter().map(|m| m.sequence).collect::<Vec<_>>(),
        [9, 2, 7, 1]
    );
    assert_eq!(
        new.iter().map(|m| m.sequence).collect::<Vec<_>>(),
        [9, 2, 7, 1, 0]
    );
    assert_eq!(
        new.iter_from(1)
            .rev()
            .map(|m| m.sequence)
            .collect::<Vec<_>>(),
        [0, 1, 7, 2]
    );
    let reordered: MessageHistory = rows.into_iter().rev().collect();
    assert!(!old.structural_prefix_of(&reordered));
}
