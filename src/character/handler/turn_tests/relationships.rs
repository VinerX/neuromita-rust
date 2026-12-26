use super::*;
use crate::{
    game_context::{GameExecutor, GameRuntimeContext},
    generation::{ModelMemoryAddPolicy, StructuredResponse},
    relationships::{Permission, PlayerPatch},
};

fn proposal(patch: serde_json::Value) -> TurnProposal {
    let response = StructuredResponse::parse(
        &serde_json::json!({
            "segments":[{"text":"answer"}],"state_update":{"relationships":{"player":patch}}
        })
        .to_string(),
    )
    .unwrap();
    let effects = response
        .proposed_effects_for(ModelMemoryAddPolicy::Ordinary, GameExecutor::Unity, &[])
        .unwrap();
    TurnProposal::validated(Arc::from("answer"), response.segments, effects)
}

fn negotiated(ctx: &mut CharacterContext) -> AcceptanceContext {
    ctx.runtime_context = Some(Arc::new(GameRuntimeContext {
        executor: GameExecutor::Unity,
        capabilities: vec![crate::relationships::CAPABILITY.to_owned()],
        ..Default::default()
    }));
    let mut token = acceptance(ctx);
    assert!(crate::relationships::enabled(ctx));
    token.player_relationship = Some(ctx.player_relationship.clone());
    token
}

fn update(h: &mut CharacterHandler, patch: serde_json::Value) -> (EventId, AcceptedResponse) {
    let (request, mut ctx) = prepare(h);
    let cause = ctx.turn.trigger.unwrap();
    let result = h
        .accept(
            request,
            negotiated(&mut ctx),
            proposal(patch),
            ConversationAudience::private_to(CharacterId::Crazy),
        )
        .unwrap();
    (cause, result)
}

#[test]
fn prompt_budget_holds_for_escaped_text_and_100_neutral_updates() {
    let mut h = handler();
    update(
        &mut h,
        serde_json::json!({"summary":"\\".repeat(350),"label":"Friend","carry":"deny"}),
    );
    for _ in 0..100 {
        let (request, mut ctx) = prepare(&mut h);
        let text = ctx.player_relationship.prompt();
        assert!(text.chars().count() <= 800);
        assert!(text.contains("Friend"));
        assert_eq!(
            ctx.player_relationship
                .state
                .summary
                .as_ref()
                .unwrap()
                .len(),
            350
        );
        let token = negotiated(&mut ctx);
        let reply = accept(&mut h, request, token).unwrap();
        assert!(reply.effects.is_empty());
        assert_eq!(
            serde_json::to_value(reply.player_access.unwrap()).unwrap()["carry"],
            "deny"
        );
    }
}

#[test]
fn stale_context_does_not_authorize_an_earlier_request() {
    let mut h = handler();
    let (request, mut ctx) = prepare(&mut h);
    let old = negotiated(&mut ctx);
    let _ = prepare(&mut h);
    let prior = h.timeline.lock().unwrap().anchor();
    let result = h.accept(
        request,
        old,
        proposal(serde_json::json!({"carry":"allow"})),
        ConversationAudience::private_to(CharacterId::Crazy),
    );
    assert!(matches!(result, Err(CharacterError::StaleState)));
    assert_eq!(h.timeline.lock().unwrap().anchor(), prior);
}

#[test]
fn rejects_malformed_or_unauthorized_changes_before_acceptance() {
    for patch in [
        serde_json::json!({}),
        serde_json::json!({"carry":"always"}),
        serde_json::json!({"owner":"Kind"}),
        serde_json::json!({"summary":"x".repeat(351)}),
        serde_json::json!({"label":"<b>friend</b>"}),
    ] {
        let body = serde_json::json!({"segments":[{"text":"answer"}],"state_update":{"relationships":{"player":patch}}});
        assert!(StructuredResponse::parse(&body.to_string()).is_err());
    }
    let mut h = handler();
    let (request, ctx) = prepare(&mut h);
    let head = h.timeline.lock().unwrap().anchor();
    assert!(!crate::relationships::enabled(&ctx));
    assert!(
        h.accept(
            request,
            acceptance(&ctx),
            proposal(serde_json::json!({"carry":"allow"})),
            ConversationAudience::private_to(CharacterId::Crazy)
        )
        .is_err()
    );
    assert_eq!(h.timeline.lock().unwrap().anchor(), head);
}

#[test]
fn accepted_reply_private_projection_and_unchanged_follow_up() {
    let mut h = handler();
    let (_, reply) = update(
        &mut h,
        serde_json::json!({"label":"Friend","summary":"Private reason","carry":"deny"}),
    );
    let wire = serde_json::to_value(reply.player_access.unwrap()).unwrap();
    assert_eq!(wire["carry"], "deny");
    assert_eq!(wire["label"], "Friend");
    assert!(!wire.to_string().contains("Private reason"));
    let (request, mut ctx) = prepare(&mut h);
    assert_eq!(
        ctx.player_relationship.state.summary.as_deref(),
        Some("Private reason")
    );
    let reply = accept(&mut h, request, negotiated(&mut ctx)).unwrap();
    assert_eq!(
        serde_json::to_value(reply.player_access.unwrap()).unwrap()["carry"],
        "deny"
    );
    assert!(reply.effects.is_empty());
    let timeline = h.timeline.lock().unwrap();
    let other = timeline
        .inspect_context_at(CharacterId::Kind, timeline.anchor())
        .unwrap();
    assert!(
        !other
            .known
            .iter()
            .any(|e| e.fact.draft.kind == EventKind::CharacterRelationshipChanged)
    );
}

#[test]
fn forgotten_causes_and_replies_replay_in_original_order() {
    let mut h = handler();
    let (first, _) = update(
        &mut h,
        serde_json::json!({"label":"Friend","carry":"allow"}),
    );
    let (second, reply) = update(&mut h, serde_json::json!({"carry":"deny"}));
    let change = |id, reveal| {
        let mut t = h.timeline.lock().unwrap();
        let selection = t.selection();
        t.change_character_knowledge(
            selection,
            CharacterId::Crazy,
            EventId::new(),
            reveal,
            vec![id],
        )
        .unwrap();
        let state = t
            .inspect_context_at(CharacterId::Crazy, t.anchor())
            .unwrap();
        crate::relationships::project(
            &state.known,
            &state.view,
            t.current_primary_turn(CharacterId::Crazy).unwrap().owner,
            None,
        )
        .unwrap()
        .state
    };
    assert_eq!(change(second, false).carry, Some(Permission::Allow));
    assert_eq!(change(first, false), PlayerPatch::default());
    assert_eq!(change(second, true).carry, Some(Permission::Deny));
    assert_eq!(change(first, true).carry, Some(Permission::Deny));
    assert_eq!(change(reply.event_id, false).carry, Some(Permission::Allow));
}

#[test]
fn first_reply_binds_existing_island_once_without_guessing_consent() {
    let mut h = handler();
    {
        let mut t = h.timeline.lock().unwrap();
        let initial = read_memory_snapshot(&t, CharacterId::Crazy).unwrap();
        crate::character::memory_access::initialize_prompt_memory(
            &mut t,
            CharacterId::Crazy,
            &initial,
            &[MemoryCommand::SeedIsland {
                island: crate::memory::MemoryIsland::Relationship,
                content: "The player is a trusted friend.".into(),
            }],
            None,
        )
        .unwrap();
    }
    let (request, mut ctx) = prepare(&mut h);
    assert!(ctx.player_relationship.prompt().contains("First import"));
    let initial = ctx.memory_islands[0].id;
    let result = h
        .accept(
            request,
            negotiated(&mut ctx),
            proposal(serde_json::json!({"label":"Friend"})),
            ConversationAudience::private_to(CharacterId::Crazy),
        )
        .unwrap();
    let access = serde_json::to_value(result.player_access.unwrap()).unwrap();
    assert_eq!(access["carry"], "ask");
    let (_, ctx) = prepare(&mut h);
    assert_eq!(ctx.memory_islands[0].id, initial);
    assert_eq!(
        ctx.player_relationship.state.label.as_deref(),
        Some("Friend")
    );
    assert!(!ctx.player_relationship.prompt().contains("First import"));
    {
        let mut t = h.timeline.lock().unwrap();
        let before = read_memory_snapshot(&t, CharacterId::Crazy).unwrap();
        edit_memory_with_capacity(
            &mut t,
            CharacterId::Crazy,
            &before,
            &[MemoryCommand::Forget { id: initial }],
            None,
        )
        .unwrap();
    }
    assert!(prepare(&mut h).1.player_relationship.state.label.is_none());
}

#[test]
fn historical_fork_excludes_later_consent() {
    let mut h = handler();
    let (input, _) = update(&mut h, serde_json::json!({"carry":"allow"}));
    let mut t = h.timeline.lock().unwrap();
    let selection = t.selection();
    let head = t.anchor().through;
    t.fork_and_select_player_input(input, CharacterId::Crazy, BranchId::new(), selection, head)
        .unwrap();
    let state = t
        .inspect_context_at(CharacterId::Crazy, t.anchor())
        .unwrap();
    assert_eq!(
        crate::relationships::project(
            &state.known,
            &state.view,
            t.current_primary_turn(CharacterId::Crazy).unwrap().owner,
            None
        )
        .unwrap()
        .state,
        PlayerPatch::default()
    );
}

#[cfg(feature = "sqlite-system")]
#[test]
fn sqlite_reopen_restores_relationship_and_reset_clears_projection() {
    use crate::timeline::{TimelineConfig, domain::SessionId};
    let path = std::env::temp_dir().join(format!("relationships-{}.db", uuid::Uuid::new_v4()));
    let root = BranchId::new();
    let session = SessionId::new();
    let open = || {
        let timeline = SessionTimeline::from_config(TimelineConfig::Sqlite {
            database: path.clone(),
            session,
            root,
        })
        .unwrap();
        CharacterHandler::for_character(
            Character::create(CharacterId::Crazy),
            Arc::new(Mutex::new(timeline)),
            GamePolicy::default(),
            None,
            None,
        )
    };
    {
        let mut h = open();
        update(
            &mut h,
            serde_json::json!({"label":"Friend","carry":"allow"}),
        );
    }
    {
        let mut h = open();
        let (_, ctx) = prepare(&mut h);
        assert_eq!(ctx.player_relationship.state.carry, Some(Permission::Allow));
        let mut timeline = h.timeline.lock().unwrap();
        let selection = timeline.selection();
        timeline
            .reset_character_context(selection, CharacterId::Crazy, EventId::new())
            .unwrap();
        drop(timeline);
        assert_eq!(
            prepare(&mut h).1.player_relationship.state,
            PlayerPatch::default()
        );
    }
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
}
