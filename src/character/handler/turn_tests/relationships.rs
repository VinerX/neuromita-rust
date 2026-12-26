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
        serde_json::json!({"permissions":{"everything":"allow"}}),
        serde_json::json!({"permissions":{"carry":"allow"}}),
        serde_json::json!({"permissions":{"patting":"yes"}}),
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
fn action_permissions_are_independent_and_replay_only_visible_changes() {
    let mut h = handler();
    let (_, reply) = update(
        &mut h,
        serde_json::json!({
            "permissions":{"hug":"allow","patting":"deny","give_item":"ask"}
        }),
    );
    let wire = serde_json::to_value(reply.player_access.unwrap()).unwrap();
    assert_eq!(wire["carry"], "ask");
    assert_eq!(wire["permissions"]["hug"], "allow");
    assert!(wire["permissions"].get("hold_hands").is_none());
    let (cause, reply) = update(
        &mut h,
        serde_json::json!({"permissions":{"hug":"deny","meal":"allow"}}),
    );
    let wire = serde_json::to_value(reply.player_access.unwrap()).unwrap();
    assert_eq!(
        wire["permissions"],
        serde_json::json!({
            "hug":"deny","patting":"deny","give_item":"ask","meal":"allow"
        })
    );
    {
        let mut t = h.timeline.lock().unwrap();
        let selection = t.selection();
        t.change_character_knowledge(
            selection,
            CharacterId::Crazy,
            EventId::new(),
            false,
            vec![cause],
        )
        .unwrap();
    }
    let (_, ctx) = prepare(&mut h);
    let permissions = &ctx.player_relationship.state.permissions;
    assert_eq!(permissions["hug"], Permission::Allow);
    assert!(!permissions.contains_key("meal"));
}

#[test]
fn all_actions_fit_the_prompt_and_the_snapshot_without_the_summary() {
    let schema = crate::relationships::schema(false);
    let keys =
        schema["properties"]["relationships"]["properties"]["player"]["properties"]["permissions"]
            ["properties"]
            .as_object()
            .unwrap();
    let mut h = handler();
    let grants: serde_json::Map<String, serde_json::Value> = keys
        .keys()
        .map(|name| (name.clone(), serde_json::json!("allow")))
        .collect();
    assert_eq!(grants.len(), 10);
    let (_, reply) = update(
        &mut h,
        serde_json::json!({
            "permissions":grants, "label":"\\".repeat(40), "summary":"x".repeat(350), "carry":"allow"
        }),
    );
    let wire = serde_json::to_value(reply.player_access.unwrap()).unwrap();
    assert_eq!(wire["permissions"], serde_json::Value::Object(grants));
    assert!(wire.get("summary").is_none());
    let (_, ctx) = prepare(&mut h);
    let prompt = ctx.player_relationship.prompt();
    assert!(prompt.chars().count() <= 800);
    assert!(prompt.contains("walk_arm_player"));
    assert!(prompt.contains("xxx"));
    assert!(prompt.ends_with('}'));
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

fn snapshot(t: &mut SessionTimeline) -> serde_json::Value {
    let query = serde_json::json!({"character":"Crazy","session":t.session().0,"branch":t.selection().branch_id.0});
    t.player_access_command(&query).unwrap()["player_access"].clone()
}

fn operation(access: &serde_json::Value, action: &str) -> serde_json::Value {
    serde_json::json!({"character":"Crazy","session":access["session"],"branch":access["branch"],
        "owner":access["owner"],"generation":access["generation"],"revision":access["revision"],
        "phase":"reserve","interaction":action,"operation":uuid::Uuid::new_v4()})
}

#[test]
fn sync_without_dialogue_and_once_reservations_are_scoped_and_atomic() {
    let mut h = handler();
    {
        let mut t = h.timeline.lock().unwrap();
        let before = t.anchor();
        let initial = snapshot(&mut t);
        assert_eq!(initial["carry"], "ask");
        assert_eq!(before, t.anchor());
    }
    update(
        &mut h,
        serde_json::json!({"carry":"once","permissions":{"hug":"once","patting":"deny"}}),
    );
    let mut t = h.timeline.lock().unwrap();
    let access = snapshot(&mut t);
    assert_eq!(access["carry"], "once");
    let mut first = operation(&access, "carry");
    for key in ["session", "branch", "owner", "generation", "revision"] {
        let mut invalid = first.clone();
        invalid[key] = if matches!(key, "generation" | "revision") {
            serde_json::json!(9999)
        } else {
            serde_json::json!(uuid::Uuid::new_v4())
        };
        assert!(t.player_access_command(&invalid).is_err());
    }
    assert!(
        t.player_access_command(&operation(&access, "patting"))
            .is_err()
    );
    assert_eq!(t.player_access_command(&first).unwrap()["duplicate"], false);
    assert_eq!(t.player_access_command(&first).unwrap()["duplicate"], true);
    let reserved = snapshot(&mut t);
    assert_eq!(reserved["carry"], "ask");
    assert_eq!(reserved["permissions"]["hug"], "once");
    assert!(
        t.player_access_command(&operation(&reserved, "carry"))
            .is_err()
    );
    first["phase"] = serde_json::json!("cancel");
    t.player_access_command(&first).unwrap();
    let restored = snapshot(&mut t);
    assert_eq!(restored["carry"], "once");
    let mut retry = operation(&restored, "carry");
    t.player_access_command(&retry).unwrap();
    retry["phase"] = serde_json::json!("confirm");
    t.player_access_command(&retry).unwrap();
    let after = t.anchor();
    assert_eq!(t.player_access_command(&retry).unwrap()["duplicate"], true);
    retry["phase"] = serde_json::json!("cancel");
    assert!(t.player_access_command(&retry).is_err());
    assert_eq!(t.anchor(), after);
    assert_eq!(snapshot(&mut t)["carry"], "ask");
    drop(t);
    assert_eq!(
        prepare(&mut h).1.player_relationship.state.carry,
        Some(Permission::Ask)
    );
}

#[test]
fn spent_grant_cannot_be_replayed_by_forgetting_and_revealing_the_reason() {
    let mut h = handler();
    let (cause, _) = update(&mut h, serde_json::json!({"permissions":{"hug":"once"}}));
    {
        let mut t = h.timeline.lock().unwrap();
        let mut request = operation(&snapshot(&mut t), "hug");
        t.player_access_command(&request).unwrap();
        request["phase"] = serde_json::json!("confirm");
        t.player_access_command(&request).unwrap();
        for reveal in [false, true] {
            let selection = t.selection();
            t.change_character_knowledge(
                selection,
                CharacterId::Crazy,
                EventId::new(),
                reveal,
                vec![cause],
            )
            .unwrap();
        }
        let access = snapshot(&mut t);
        assert_eq!(access["permissions"]["hug"], "ask");
        assert!(t.player_access_command(&operation(&access, "hug")).is_err());
    }
    update(&mut h, serde_json::json!({"permissions":{"hug":"once"}}));
    let mut t = h.timeline.lock().unwrap();
    assert_eq!(snapshot(&mut t)["permissions"]["hug"], "once");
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
            serde_json::json!({"label":"Friend","carry":"allow","permissions":{"hug":"once"}}),
        );
        timed_update(
            &mut h,
            900,
            serde_json::json!({"meal":{"decision":"allow","seconds":3}}),
        );
        let mut t = h.timeline.lock().unwrap();
        let mut reserve = operation(&snapshot(&mut t), "hug");
        t.player_access_command(&reserve).unwrap();
        reserve["phase"] = serde_json::json!("confirm");
        t.player_access_command(&reserve).unwrap();
    }
    {
        let mut h = open();
        assert_eq!(
            snapshot(&mut h.timeline.lock().unwrap())["permissions"]["hug"],
            "ask"
        );
        let (_, ctx) = prepare(&mut h);
        assert_eq!(ctx.player_relationship.state.carry, Some(Permission::Allow));
        assert_eq!(
            clock_snapshot(&mut h.timeline.lock().unwrap(), 3500)["timed"]["meal"]["until_ms"],
            3900
        );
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

fn timed_update(
    h: &mut CharacterHandler,
    now: u64,
    temporary: serde_json::Value,
) -> serde_json::Value {
    let (request, mut ctx) = prepare(h);
    ctx.player_relationship.time_ms = Some(now);
    let response = h
        .accept(
            request,
            negotiated(&mut ctx),
            proposal(serde_json::json!({"temporary":temporary})),
            ConversationAudience::private_to(CharacterId::Crazy),
        )
        .unwrap();
    serde_json::to_value(response.player_access.unwrap()).unwrap()
}

fn clock_snapshot(t: &mut SessionTimeline, now: u64) -> serde_json::Value {
    let query = serde_json::json!({"character":"Crazy","session":t.session().0,"branch":t.selection().branch_id.0,
        "relationship_time_ms":now});
    t.player_access_command(&query).unwrap()["player_access"].clone()
}

#[test]
fn deadlines_use_the_original_game_clock_and_keep_the_base_rule() {
    use serde_json::json;
    let mut h = handler();
    update(
        &mut h,
        json!({"carry":"deny","permissions":{"hug":"once","meal":"allow"}}),
    );
    let access = timed_update(
        &mut h,
        1250,
        json!({
            "carry":{"decision":"allow","seconds":60}, "hug":{"decision":"ask","seconds":2},
            "meal":{"decision":"deny","seconds":20}
        }),
    );
    assert_eq!(
        access["timed"]["carry"],
        json!({"decision":"allow","start_ms":1250,"until_ms":61250})
    );
    assert_eq!(access["carry"], "deny");
    assert_eq!(access["permissions"]["hug"], "once");
    {
        let mut t = h.timeline.lock().unwrap();
        let head = t.anchor();
        assert_eq!(clock_snapshot(&mut t, 1250), access);
        assert_eq!(clock_snapshot(&mut t, 3249), access);
        let old = snapshot(&mut t);
        assert!(old.get("timed").is_none());
        assert_eq!(old["permissions"]["meal"], "deny");
        let mut req = operation(&access, "hug");
        assert!(t.player_access_command(&req).is_err());
        for ms in [50, 1250, 3249] {
            req["relationship_time_ms"] = json!(ms);
            assert!(t.player_access_command(&req).is_err());
        }
        assert_eq!(head, t.anchor());
        req["relationship_time_ms"] = json!(3250);
        t.player_access_command(&req).unwrap();
        req["phase"] = json!("confirm");
        t.player_access_command(&req).unwrap();
    }
    let (_, mut ctx) = prepare(&mut h);
    ctx.player_relationship.time_ms = Some(3250);
    let prompt = ctx.player_relationship.prompt();
    assert!(prompt.contains(r#""carry":"allow""#));
    assert!(prompt.contains(r#""hug":"ask""#));
    assert!(
        ctx.player_relationship
            .temporary_prompt()
            .unwrap()
            .contains("carry=58s")
    );
    ctx.player_relationship.time_ms = Some(61250);
    assert!(ctx.player_relationship.temporary_prompt().is_none());
    assert!(
        ctx.player_relationship
            .prompt()
            .contains(r#""carry":"deny""#)
    );
    update(&mut h, json!({"carry":"ask"}));
    let wire = clock_snapshot(&mut h.timeline.lock().unwrap(), 61250);
    assert!(wire["timed"].get("carry").is_none());
    assert_eq!(wire["permissions"]["hug"], "ask");
}

#[test]
fn timed_rules_require_a_clock_and_one_valid_decision_per_action() {
    use serde_json::json;
    for rule in [
        json!({"temporary":{"hug":{"decision":"once","seconds":1}}}),
        json!({"temporary":{"carry":{"decision":"allow","seconds":0}}}),
        json!({"temporary":{"all":{"decision":"ask","seconds":30}}}),
        json!({"temporary":{"meal":{"decision":"deny","seconds":65536}}}),
        json!({"temporary":{"meal":{"decision":"deny","seconds":-1}}}),
        json!({"carry":"allow","temporary":{"carry":{"decision":"deny","seconds":5}}}),
        json!({"permissions":{"hug":"allow"},"temporary":{"hug":{"decision":"deny","seconds":5}}}),
    ] {
        let body = json!({"segments":[{"text":"answer"}],"state_update":{"relationships":{"player":rule}}});
        assert!(StructuredResponse::parse(&body.to_string()).is_err());
    }
    let mut h = handler();
    let (request, mut ctx) = prepare(&mut h);
    let head = h.timeline.lock().unwrap().anchor();
    assert!(
        h.accept(
            request,
            negotiated(&mut ctx),
            proposal(json!({"temporary":{"hug":{"decision":"allow","seconds":1}}})),
            ConversationAudience::private_to(CharacterId::Crazy)
        )
        .is_err()
    );
    assert_eq!(head, h.timeline.lock().unwrap().anchor());
}

#[test]
fn all_timed_actions_fit_both_prompt_budgets_and_fork_discards_newer_changes() {
    use serde_json::json;
    let mut h = handler();
    update(
        &mut h,
        json!({"label":char::from(92).to_string().repeat(40),"summary":"x".repeat(350)}),
    );
    let schema = crate::relationships::schema(true);
    let keys=schema["properties"]["relationships"]["properties"]["player"]["properties"]["temporary"]["properties"].as_object().unwrap();
    assert_eq!(keys.len(), 11);
    let rules: serde_json::Map<String, serde_json::Value> = keys
        .keys()
        .map(|k| (k.clone(), json!({"decision":"allow","seconds":65535})))
        .collect();
    timed_update(&mut h, 500, json!(rules));
    let (_, mut ctx) = prepare(&mut h);
    ctx.player_relationship.time_ms = Some(500);
    assert!(ctx.player_relationship.prompt().chars().count() <= 800);
    assert!(
        ctx.player_relationship
            .temporary_prompt()
            .unwrap()
            .chars()
            .count()
            <= 300
    );
    let (input, _) = update(&mut h, json!({"carry":"deny"}));
    let mut t = h.timeline.lock().unwrap();
    assert!(clock_snapshot(&mut t, 1000)["timed"].get("carry").is_none());
    let selection = t.selection();
    let head = t.anchor().through;
    t.fork_and_select_player_input(input, CharacterId::Crazy, BranchId::new(), selection, head)
        .unwrap();
    assert_eq!(
        clock_snapshot(&mut t, 1000)["timed"]["carry"]["until_ms"],
        65535500
    );
}
