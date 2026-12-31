use super::*;
use crate::{
    game_context::{GameExecutor, GameRuntimeContext},
    generation::{ModelMemoryAddPolicy, StructuredResponse},
    relationships::{Permission, PlayerPatch},
};

fn proposal(patch: serde_json::Value) -> TurnProposal {
    relationship_proposal(serde_json::json!({"player":patch}))
}

fn relationship_proposal(patch: serde_json::Value) -> TurnProposal {
    let response = StructuredResponse::parse(
        &serde_json::json!({
            "segments":[{"text":"answer"}],"state_update":{"relationships":patch}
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
    assert!(ctx.player_relationship_enabled());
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
    assert!(!ctx.player_relationship_enabled());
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
    assert_eq!(grants.len(), 15);
    assert!(grants.contains_key("lap_player_rests") && grants.contains_key("lap_mita_rests"));
    assert!(grants.contains_key("lap_rest"));
    assert!(grants.contains_key("kiss") && grants.contains_key("romance_hold"));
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
        crate::timeline::relationship_events::project(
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
        crate::timeline::relationship_events::project(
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
fn player_contact_schema_matches_hug_and_excludes_peers() {
    for timed in [false, true] {
        let schema = crate::relationships::turn_schema(timed, 1);
        let targets = &schema["properties"]["relationships"]["properties"];
        let player = &targets["player"]["properties"];
        assert_eq!(player.get("temporary").is_some(), timed);
        for action in ["kiss", "romance_hold", "lap_rest"] {
            for field in ["permissions", "temporary"] {
                if let Some(section) = player.get(field) {
                    let rules = &section["properties"];
                    assert!(rules[action].is_object());
                    assert_eq!(rules[action], rules["hug"]);
                }
            }
            assert!(targets["peer"]["properties"].get(action).is_none());
            assert!(!crate::relationships::PAIR_GAMES.contains(&action));
        }
    }
}

#[test]
fn player_contact_deadlines_preserve_independent_once_grants() {
    use serde_json::json;
    let mut h = handler();
    update(
        &mut h,
        json!({"permissions":{"kiss":"once","romance_hold":"once","lap_rest":"once"}}),
    );
    timed_update(
        &mut h,
        1250,
        json!({
            "kiss":{"decision":"deny","seconds":1},
            "romance_hold":{"decision":"ask","seconds":2},
            "lap_rest":{"decision":"ask","seconds":300}
        }),
    );
    let mut t = h.timeline.lock().unwrap();
    for (action, deadline) in [
        ("kiss", 2250_u64),
        ("romance_hold", 3250),
        ("lap_rest", 301250),
    ] {
        let before = clock_snapshot(&mut t, deadline - 1);
        assert_eq!(before["timed"][action]["until_ms"], deadline);
        assert_eq!(before["permissions"][action], "once");
        let mut blocked = operation(&before, action);
        blocked["relationship_time_ms"] = json!(deadline - 1);
        assert!(t.player_access_command(&blocked).is_err());
        for phase in ["cancel", "confirm"] {
            let access = clock_snapshot(&mut t, deadline);
            assert_eq!(access["permissions"][action], "once");
            let mut request = operation(&access, action);
            request["relationship_time_ms"] = json!(deadline);
            t.player_access_command(&request).unwrap();
            request["phase"] = json!(phase);
            t.player_access_command(&request).unwrap();
            assert_eq!(
                t.player_access_command(&request).unwrap()["duplicate"],
                true
            );
        }
        let spent = clock_snapshot(&mut t, deadline);
        assert_eq!(spent["permissions"][action], "ask");
        let mut retry = operation(&spent, action);
        retry["relationship_time_ms"] = json!(deadline);
        assert!(t.player_access_command(&retry).is_err());
    }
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
        json!({"temporary":{"kiss":{"decision":"once","seconds":1}}}),
        json!({"temporary":{"romance_hold":{"decision":"allow","seconds":65536}}}),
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
    assert_eq!(keys.len(), 16);
    assert!(keys.contains_key("lap_player_rests") && keys.contains_key("lap_mita_rests"));
    assert!(keys.contains_key("lap_rest"));
    assert!(keys.contains_key("kiss") && keys.contains_key("romance_hold"));
    let rules: serde_json::Map<String, serde_json::Value> = keys
        .keys()
        .map(|k| (k.clone(), json!({"decision":"allow","seconds":65535})))
        .collect();
    timed_update(&mut h, 500, json!(rules));
    let (_, mut ctx) = prepare(&mut h);
    ctx.player_relationship.time_ms = Some(500);
    ctx.player_relationship.social=serde_json::from_value(json!({"nearby":[{"actor_id":"kind-a","character":"Kind"},{"actor_id":"b".repeat(128),"character":"Kind"}],"ask":"walk_hand_player","mood":"bored"})).unwrap();
    ctx.player_relationship.fit_participants();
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

#[test]
fn peer_updates_are_directed_private_and_replay_only_with_their_cause() {
    use serde_json::json;
    let mut h = handler();
    let (request, mut ctx) = prepare(&mut h);
    ctx.player_relationship.social =
        serde_json::from_value(json!({"nearby":[{"actor_id":"kind-a","character":"Kind"}]}))
            .unwrap();
    let cause = ctx.turn.trigger.unwrap();
    let patch = json!({"peer":{"target":1,"label":"private peer view","hand_chain":"allow","invite_walk":true,"games":{"cards":"allow","hammer":"deny"},"invite_game":"cards"}});
    let response = StructuredResponse::parse(
        &json!({"segments":[{"text":"answer"}],"state_update":{"relationships":patch}}).to_string(),
    )
    .unwrap();
    let effects = response
        .proposed_effects_for(ModelMemoryAddPolicy::Ordinary, GameExecutor::Unity, &[])
        .unwrap();
    let proposed = TurnProposal::validated(Arc::from("answer"), response.segments, effects);
    let reply = h
        .accept(
            request,
            negotiated(&mut ctx),
            proposed,
            ConversationAudience::private_to(CharacterId::Crazy),
        )
        .unwrap();
    let packet = json!(reply.player_access);
    assert_eq!(packet["peers"][0]["target"]["actor_id"], "kind-a");
    assert_eq!(packet["peers"][0]["hand_chain"], "allow");
    assert_eq!(packet["peers"][0]["games"]["cards"], "allow");
    assert_eq!(packet["peers"][0]["games"]["hammer"], "deny");
    assert_eq!(packet["peers"][0]["invite_game"], "cards");
    assert!(!packet.to_string().contains("private peer view"));
    assert_eq!(packet["carry"], "ask");
    let (_, mut later) = prepare(&mut h);
    later.player_relationship.social = ctx.player_relationship.social.clone();
    assert!(
        later
            .player_relationship
            .social_prompt()
            .unwrap()
            .contains("private peer view")
    );
    later.player_relationship.social.nearby[0].epoch = Some(1);
    assert!(
        !later
            .player_relationship
            .social_prompt()
            .unwrap()
            .contains("private peer view")
    );
    let mut t = h.timeline.lock().unwrap();
    assert_eq!(snapshot(&mut t)["peers"][0]["invite_walk"], true);
    let selection = t.selection();
    t.change_character_knowledge(
        selection,
        CharacterId::Crazy,
        EventId::new(),
        false,
        vec![cause],
    )
    .unwrap();
    assert!(snapshot(&mut t).get("peers").is_none());
}

#[test]
fn mind_control_never_manufactures_consent_or_peer_intent() {
    use serde_json::json;
    let mut projection = crate::relationships::PlayerProjection::default();
    projection.social.controlled = true;
    projection.time_ms = Some(1);
    let permits = |patch| projection.permits(&serde_json::from_value(patch).unwrap());
    assert!(permits(json!({"player":{"carry":"deny"}})));
    assert!(!permits(json!({"player":{"carry":"once"}})));
    assert!(!permits(json!({"player":{"permissions":{"hug":"allow"}}})));
    assert!(!permits(
        json!({"player":{"temporary":{"meal":{"decision":"allow","seconds":5}}}})
    ));
    assert!(!permits(json!({"peer":{"target":1,"invite_walk":true}})));
    assert!(!permits(json!({"player":{"label":"Best friend"}})));
}

#[test]
fn controlled_grants_do_not_cancel_speech_or_consume_the_first_import() {
    use serde_json::json;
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
                content: "An earlier meeting.".into(),
            }],
            None,
        )
        .unwrap();
    }
    for patch in [
        json!({"player":{"carry":"once","permissions":{"hug":"allow"}}}),
        json!({"player":{"label":"Friend","summary":"Private"}}),
        json!({"player":{"temporary":{"kiss":{"decision":"allow","seconds":5}}}}),
        json!({"peer":{"target":1,"invite_walk":true}}),
    ] {
        let (request, mut ctx) = prepare(&mut h);
        ctx.player_relationship.time_ms = Some(1000);
        ctx.player_relationship.social = serde_json::from_value(json!({
            "controlled":true, "nearby":[{"actor_id":"kind-a","character":"Kind"}]
        }))
        .unwrap();
        assert!(ctx.player_relationship.initial_source.is_some());
        let reply = h
            .accept(
                request,
                negotiated(&mut ctx),
                relationship_proposal(patch),
                ConversationAudience::private_to(CharacterId::Crazy),
            )
            .unwrap();
        assert_eq!(reply.text.as_ref(), "answer");
        assert_eq!(reply.segments.len(), 1);
        assert!(reply.effects.is_empty());
        let access = json!(reply.player_access);
        assert_eq!(access["carry"], "ask");
        assert!(access["label"].is_null());
        for key in ["permissions", "timed", "peers"] {
            assert!(access.get(key).is_none());
        }
        let mut timeline = h.timeline.lock().unwrap();
        assert_eq!(clock_snapshot(&mut timeline, 1000), access);
    }
    assert!(
        prepare(&mut h)
            .1
            .player_relationship
            .initial_source
            .is_some()
    );
}

#[test]
fn controlled_mixed_update_only_commits_explicit_restrictions() {
    use serde_json::json;
    let mut h = handler();
    update(
        &mut h,
        json!({"label":"Known","carry":"deny","permissions":{"hug":"allow"}}),
    );
    let (request, mut ctx) = prepare(&mut h);
    ctx.player_relationship.time_ms = Some(1000);
    ctx.player_relationship.social = serde_json::from_value(json!({
        "controlled":true,"nearby":[{"actor_id":"kind-a","character":"Kind"}]
    }))
    .unwrap();
    let reply = h
        .accept(
            request,
            negotiated(&mut ctx),
            relationship_proposal(json!({
                "player":{
                    "label":"Friend","summary":"Private","carry":"allow",
                    "permissions":{"hug":"deny","patting":"ask","kiss":"once"},
                    "temporary":{
                        "meal":{"decision":"deny","seconds":3},
                        "hold_hands":{"decision":"ask","seconds":4},
                        "give_item":{"decision":"allow","seconds":5}
                    }
                },
                "peer":{"target":1,"hand_chain":"allow","invite_walk":true}
            })),
            ConversationAudience::private_to(CharacterId::Crazy),
        )
        .unwrap();
    let [AppliedEffect::RelationshipChanged(change)] = reply.effects.as_ref() else {
        panic!("expected exactly one relationship effect");
    };
    let effect = json!(change);
    assert!(effect["peer"].is_null());
    assert_eq!(
        effect["player"],
        json!({
            "permissions":{"hug":"deny","patting":"ask"},
            "temporary":{
                "meal":{"decision":"deny","seconds":3},
                "hold_hands":{"decision":"ask","seconds":4}
            }
        })
    );
    let access = json!(reply.player_access);
    assert_eq!(access["carry"], "deny");
    assert_eq!(access["label"], "Known");
    assert_eq!(access["permissions"], effect["player"]["permissions"]);
    assert_eq!(access["timed"]["meal"]["decision"], "deny");
    assert_eq!(access["timed"]["hold_hands"]["decision"], "ask");
    assert!(access["timed"].get("give_item").is_none());
    assert!(access.get("peers").is_none());
    assert_eq!(
        clock_snapshot(&mut h.timeline.lock().unwrap(), 1000),
        access
    );
    assert!(
        prepare(&mut h)
            .1
            .player_relationship
            .state
            .summary
            .is_none()
    );
}

#[test]
fn controlled_access_rejects_an_unfiltered_update_at_the_snapshot_boundary() {
    use serde_json::json;
    let mut h = handler();
    let (_, mut ctx) = prepare(&mut h);
    ctx.player_relationship.social.controlled = true;
    ctx.player_relationship.state.carry = Some(Permission::Deny);
    let patch =
        serde_json::from_value(json!({"player":{"carry":"allow","label":"Friend"}})).unwrap();
    let access = crate::relationships::PlayerAccess::accepted(
        ctx.turn.owner,
        ctx.turn.selection.branch_id,
        ctx.turn.selection.generation,
        ctx.anchor.through,
        ctx.player_relationship,
        Some(&patch),
    );
    let snapshot = json!(access);
    assert_eq!(snapshot["carry"], "deny");
    assert!(snapshot["label"].is_null());
}

#[test]
fn controlled_filter_cannot_hide_duplicates_bad_targets_or_missing_authority() {
    use serde_json::json;
    for case in [
        "duplicate",
        "clock",
        "peer",
        "malformed",
        "cause",
        "capability",
    ] {
        let mut h = handler();
        let (request, mut ctx) = prepare(&mut h);
        ctx.player_relationship.social.controlled = true;
        let mut token = negotiated(&mut ctx);
        let mut proposed = proposal(json!({"carry":"allow"}));
        match case {
            "duplicate" => {
                let mut effects = proposed.effects().to_vec();
                effects.extend_from_slice(proposal(json!({"carry":"deny"})).effects());
                proposed = TurnProposal::validated(
                    Arc::clone(proposed.text()),
                    proposed.segments().to_vec(),
                    effects,
                );
            }
            "clock" => {
                proposed = proposal(json!({"temporary":{"meal":{"decision":"allow","seconds":1}}}));
            }
            "peer" => {
                proposed = relationship_proposal(json!({"peer":{"target":1,"invite_walk":true}}));
            }
            "malformed" => {
                proposed = TurnProposal::validated(
                    Arc::clone(proposed.text()),
                    proposed.segments().to_vec(),
                    vec![ResponseEffect::UpdatePlayerRelationship(Default::default())],
                );
            }
            "cause" => token.intent = TurnIntent::Initiate,
            "capability" => token.player_relationship = None,
            _ => unreachable!(),
        }
        let before = h.timeline.lock().unwrap().anchor();
        assert!(
            h.accept(
                request,
                token,
                proposed,
                ConversationAudience::private_to(CharacterId::Crazy),
            )
            .is_err(),
            "{case}"
        );
        assert_eq!(h.timeline.lock().unwrap().anchor(), before, "{case}");
    }
}

#[test]
fn social_participants_require_distinct_lives_and_in_range_targets() {
    use crate::relationships::{PlayerProjection, SocialInput};
    use serde_json::json;
    let peer = json!({"actor_id":"k","character":"Kind"});
    let input = |value| serde_json::from_value::<SocialInput>(value).unwrap();
    assert!(!input(json!({"nearby":[peer,peer]})).validate(CharacterId::Crazy, None));
    assert!(!input(json!({"nearby":[peer]})).validate(CharacterId::Kind, None));
    let mut p = PlayerProjection::default();
    p.social = input(json!({"nearby":[peer]}));
    assert!(p.social.validate(CharacterId::Crazy, None));
    for patch in [
        json!({"target":0,"invite_walk":true}),
        json!({"target":2,"hand_chain":"allow"}),
        json!({"target":1,"hand_chain":"once"}),
        json!({"target":1,"games":{"cards":"once"}}),
        json!({"target":1,"games":{"unknown":"allow"}}),
        json!({"target":1,"invite_game":"invalid"}),
        json!({"target":1,"label":"<bad>"}),
    ] {
        assert!(!p.permits(&serde_json::from_value(json!({"peer":patch})).unwrap()));
    }
}

#[test]
fn observed_social_results_are_private_idempotent_and_do_not_grant_access() {
    use serde_json::json;
    let h = handler();
    let mut t = h.timeline.lock().unwrap();
    let access = snapshot(&mut t);
    let mut request = operation(&access, "follow_player");
    request.as_object_mut().unwrap().remove("phase");
    request["occurred_ms"] = json!(1234);
    request["outcome"] =
        json!({"action":"forced_follow","follower":{"actor_id":"a","character":"Kind"}});
    assert!(t.player_access_command(&request).is_err());
    request["outcome"]["follower"]["character"] = json!("Crazy");
    assert_eq!(t.player_access_command(&request).unwrap()["recorded"], true);
    let at = t.anchor();
    t.player_access_command(&request).unwrap();
    assert_eq!(at, t.anchor());
    let mine = t.inspect_context_at(CharacterId::Crazy, at).unwrap();
    assert!(mine.known.iter().any(|event| {
        event
            .fact
            .draft
            .payload
            .get("text")
            .and_then(|v| v.as_str())
            .is_some_and(|s| s.contains("mind control"))
    }));
    let other = t.inspect_context_at(CharacterId::Kind, at).unwrap();
    assert!(
        !other
            .known
            .iter()
            .any(|event| event.fact.draft.kind == crate::timeline::domain::EventKind::UnityEvent)
    );
    assert_eq!(snapshot(&mut t)["carry"], "ask");
    request["outcome"]["action"] = json!("saw_follow");
    assert!(t.player_access_command(&request).is_err());
    request["operation"] = json!(uuid::Uuid::new_v4());
    assert!(t.player_access_command(&request).is_ok());
    let seen = t
        .inspect_context_at(CharacterId::Crazy, t.anchor())
        .unwrap();
    let last = seen.known.last().unwrap().fact.draft.payload["text"]
        .as_str()
        .unwrap();
    assert!(last.contains("started following") && !last.contains("mind control"));
}

#[test]
fn controlled_actions_are_private_and_game_ids_are_checked() {
    use serde_json::json;
    let h = handler();
    let mut t = h.timeline.lock().unwrap();
    let mut req = operation(&snapshot(&mut t), "give_item");
    req.as_object_mut().unwrap().remove("phase");
    req["occurred_ms"] = json!(1234);
    let me = json!({"actor_id":"a","character":"Crazy"});
    let other = json!({"actor_id":"b","character":"Kind"});
    req["outcome"] = json!({"action":"forced_action","recipient":other,"interaction":"give_item"});
    assert!(t.player_access_command(&req).is_err());
    req["outcome"]["recipient"] = me.clone();
    req["outcome"]["interaction"] = json!("unknown");
    assert!(t.player_access_command(&req).is_err());
    for name in [
        "give_item",
        "hug",
        "patting",
        "kiss",
        "romance_hold",
        "lap_rest",
        "carry",
        "meal",
        "hand_chain",
        "hold_hands",
        "walk_hand_player",
        "walk_hand_mita",
        "walk_arm_player",
        "follow_player",
        "cards",
        "hammer",
        "tv.fight",
        "tv.pinguin",
        "dance",
    ] {
        req["operation"] = json!(uuid::Uuid::new_v4());
        req["outcome"]["interaction"] = json!(name);
        assert!(t.player_access_command(&req).is_ok(), "{name}");
    }
    req["operation"] = json!(uuid::Uuid::new_v4());
    req["outcome"] = json!({"action":"game_started","leader":other,"partner":me,"game":"unlisted"});
    assert!(t.player_access_command(&req).is_err());
    req["outcome"]["game"] = json!("cards");
    assert!(t.player_access_command(&req).is_ok());
    assert_eq!(snapshot(&mut t)["carry"], "ask");
}

#[test]
fn negotiated_reply_ignores_attitude_but_keeps_stress() {
    for direct in [true, false] {
        let mut h = handler();
        let (request, mut ctx) = prepare(&mut h);
        let before = (ctx.state.attitude, ctx.state.stress);
        let response = StructuredResponse::parse(
            r#"{"segments":[{"text":"answer"}],"attitude_change":2,"stress_change":1}"#,
        )
        .unwrap();
        let effects = response
            .proposed_effects_for(ModelMemoryAddPolicy::Ordinary, GameExecutor::Unity, &[])
            .unwrap();
        let proposed = TurnProposal::validated(Arc::from("answer"), response.segments, effects);
        let token = if direct {
            negotiated(&mut ctx)
        } else {
            let mut token = acceptance(&ctx);
            token.qualitative_relationships = true;
            token
        };
        let result = h
            .accept(
                request,
                token,
                proposed,
                ConversationAudience::private_to(CharacterId::Crazy),
            )
            .unwrap();
        assert_eq!(result.state_after.attitude, before.0);
        assert_eq!(result.state_after.stress, before.1 + 1.0);
    }
}

mod private_reaction {
    use super::*;
    use crate::timeline::{
        conversation::ConversationSpeaker,
        domain::CausalRelation,
        ingress::{SemanticEvent, UnityObservation},
    };
    use serde_json::json;

    fn observe(h: &CharacterHandler, marked: bool) -> EventId {
        observe_action(h, marked, "patting")
    }

    fn observe_action(h: &CharacterHandler, marked: bool, action: &str) -> EventId {
        let mut event = SemanticEvent::new(EventKind::UnityEvent, [CharacterId::Crazy]);
        event.payload.insert(
            "text".into(),
            json!(format!(
                "[PlayerInteractionRequest] The player requests permission for {action}."
            )),
        );
        if marked {
            event
                .payload
                .insert("relationship_ask".into(), json!(action));
        }
        let id = event.id;
        let mut timeline = h.timeline.lock().unwrap();
        let turn = timeline.current_primary_turn(CharacterId::Crazy).unwrap();
        timeline
            .ingest_unity_runtime(
                turn,
                RequestId(id.0),
                "react",
                vec![UnityObservation::Reaction(event)],
            )
            .unwrap();
        id
    }

    fn context(h: &mut CharacterHandler, cause: EventId, ask: Option<&str>) -> CharacterContext {
        let mut ctx = h
            .context(
                RequestId(cause.0),
                Arc::from("React to the observed event."),
                TurnIntent::React(cause),
                ContextPosition::Latest,
            )
            .unwrap();
        let runtime = GameRuntimeContext {
            executor: GameExecutor::Unity,
            capabilities: vec![crate::relationships::CAPABILITY.to_owned()],
            qualitative_relationships: true,
            relationship_social: serde_json::from_value(json!({"ask":ask})).unwrap(),
            ..Default::default()
        };
        ctx.player_relationship.social = runtime.relationship_social.clone();
        ctx.runtime_context = Some(Arc::new(runtime));
        ctx
    }

    fn grant(
        h: &mut CharacterHandler,
        ctx: &CharacterContext,
    ) -> Result<AcceptedResponse, CharacterError> {
        let mut audience = ConversationAudience::player_to(CharacterId::Crazy);
        audience.targets = [ConversationSpeaker::Player].into();
        let mut token = acceptance(ctx);
        token.qualitative_relationships = true;
        // Exercise acceptance independently even when the generation gate rejects this cause.
        token.player_relationship = Some(ctx.player_relationship.clone());
        h.accept(
            RequestId(ctx.turn.trigger.unwrap().0),
            token,
            proposal(json!({"permissions":{"patting":"once"}})),
            audience,
        )
    }

    fn grant_once(h: &mut CharacterHandler) -> (EventId, AcceptedResponse) {
        let cause = observe(h, true);
        let ctx = context(h, cause, Some("patting"));
        assert!(ctx.player_relationship_enabled());
        let reply = grant(h, &ctx).unwrap();
        assert_eq!(
            json!(reply.player_access)["permissions"],
            json!({"patting":"once"})
        );
        (cause, reply)
    }

    #[test]
    fn pat_once_replays_only_for_the_recipient_with_both_cause_and_reply() {
        let mut h = handler();
        let (cause, reply) = grant_once(&mut h);
        let next = h
            .context(
                RequestId::new(),
                Arc::from(""),
                TurnIntent::Initiate,
                ContextPosition::Latest,
            )
            .unwrap();
        assert_eq!(
            next.player_relationship.state.permissions["patting"],
            Permission::Once
        );
        let mut neighbor = CharacterHandler::for_character(
            Character::create(CharacterId::Kind),
            Arc::clone(&h.timeline),
            GamePolicy::default(),
            None,
            None,
        );
        assert!(
            neighbor
                .context(
                    RequestId::new(),
                    Arc::from(""),
                    TurnIntent::React(cause),
                    ContextPosition::Latest
                )
                .is_err()
        );
        let mut timeline = h.timeline.lock().unwrap();
        assert_eq!(
            snapshot(&mut timeline)["permissions"],
            json!({"patting":"once"})
        );
        let at = timeline.anchor();
        let mine = timeline.inspect_context_at(CharacterId::Crazy, at).unwrap();
        assert!(mine.known.iter().any(|e| {
            let draft = &e.fact.draft;
            draft.id == reply.event_id
                && draft
                    .links
                    .iter()
                    .any(|link| link.relation == CausalRelation::ReactTo && link.event_id == cause)
        }));
        let other = timeline.inspect_context_at(CharacterId::Kind, at).unwrap();
        assert!(!other.known.iter().any(|e| {
            let draft = &e.fact.draft;
            draft.id == cause
                || draft.id == reply.event_id
                || draft.kind == EventKind::CharacterRelationshipChanged
        }));
        let query = json!({"character":"Kind","session":timeline.session().0,"branch":timeline.selection().branch_id.0});
        let access = timeline.player_access_command(&query).unwrap();
        assert!(access["player_access"].is_object());
        assert!(
            access["player_access"]["permissions"]
                .get("patting")
                .is_none()
        );

        for target in [cause, reply.event_id] {
            for reveal in [false, true] {
                let selection = timeline.selection();
                timeline
                    .change_character_knowledge(
                        selection,
                        CharacterId::Crazy,
                        EventId::new(),
                        reveal,
                        vec![target],
                    )
                    .unwrap();
                let access = snapshot(&mut timeline);
                if reveal {
                    assert_eq!(access["permissions"]["patting"], "once");
                } else {
                    assert!(access["permissions"].get("patting").is_none());
                }
            }
        }
    }

    #[test]
    fn pat_once_cannot_be_reserved_or_confirmed_as_hug() {
        let mut h = handler();
        grant_once(&mut h);
        let mut timeline = h.timeline.lock().unwrap();
        let access = snapshot(&mut timeline);
        let before = timeline.anchor();
        assert!(
            timeline
                .player_access_command(&operation(&access, "hug"))
                .is_err()
        );
        assert_eq!(timeline.anchor(), before);
        let mut pat = operation(&access, "patting");
        timeline.player_access_command(&pat).unwrap();
        pat["phase"] = json!("confirm");
        let mut mixed = pat.clone();
        mixed["interaction"] = json!("hug");
        let reserved = timeline.anchor();
        assert!(timeline.player_access_command(&mixed).is_err());
        assert_eq!(timeline.anchor(), reserved);
        timeline.player_access_command(&pat).unwrap();
        let spent = snapshot(&mut timeline);
        assert_eq!(spent["permissions"]["patting"], "ask");
        assert!(
            timeline
                .player_access_command(&operation(&spent, "patting"))
                .is_err()
        );
    }

    #[test]
    fn text_another_trigger_or_mismatched_social_action_cannot_authorize_pat() {
        let mut h = handler();
        let marked = observe(&h, true);
        let plain = observe(&h, false);
        let mut unnegotiated = context(&mut h, marked, Some("patting"));
        unnegotiated.runtime_context = None;
        assert!(!unnegotiated.player_relationship_enabled());
        for (cause, ask) in [
            (plain, Some("patting")),
            (marked, Some("hug")),
            (marked, None),
        ] {
            let ctx = context(&mut h, cause, ask);
            assert!(!ctx.player_relationship_enabled(), "{cause:?} {ask:?}");
            let before = h.timeline.lock().unwrap().anchor();
            assert!(grant(&mut h, &ctx).is_err(), "{cause:?} {ask:?}");
            assert_eq!(h.timeline.lock().unwrap().anchor(), before);
        }
    }

    #[test]
    fn personal_reaction_keeps_speech_but_only_negotiated_turns_can_propose_consent() {
        for marked in [false, true] {
            let mut h = handler();
            let cause = observe_action(&h, marked, "lap_rest");
            let ctx = context(&mut h, cause, marked.then_some("lap_rest"));
            let mut response = StructuredResponse::parse(
                &json!({
                    "segments":[{"text":"Yes"}],
                    "state_update":{"relationships":{"player":{"permissions":{"lap_rest":"once"}}}}
                })
                .to_string(),
            )
            .unwrap();
            response.filter_unavailable_relationships(&ctx);
            assert_eq!(response.full_text().as_ref(), "Yes");
            let effects = response
                .proposed_effects_for(ModelMemoryAddPolicy::Ordinary, GameExecutor::Unity, &[])
                .unwrap();
            assert_eq!(effects.len(), usize::from(marked));
            if marked {
                let mut projection = ctx.player_relationship.clone();
                let instruction = projection.consent_instruction().unwrap();
                assert!(
                    instruction.contains("state_update.relationships.player.permissions.lap_rest")
                );
                assert!(instruction.contains("\"once\""));
                projection.social.controlled = true;
                assert!(projection.consent_instruction().is_none());
            }
        }
    }

    #[test]
    fn spoken_yes_and_five_minute_ask_do_not_grant_lap_rest() {
        for patch in [
            None,
            Some(json!({"temporary":{"lap_rest":{"decision":"ask","seconds":300}}})),
        ] {
            let mut h = handler();
            let cause = observe_action(&h, true, "lap_rest");
            let mut ctx = context(&mut h, cause, Some("lap_rest"));
            assert!(ctx.player_relationship_enabled());
            ctx.player_relationship.time_ms = Some(1250);
            let mut token = acceptance(&ctx);
            token.qualitative_relationships = true;
            token.player_relationship = Some(ctx.player_relationship.clone());
            let mut body = json!({"segments":[{"text":"Yes"}]});
            if let Some(player) = patch {
                body["state_update"] = json!({"relationships":{"player":player}});
            }
            let response = StructuredResponse::parse(&body.to_string()).unwrap();
            let effects = response
                .proposed_effects_for(ModelMemoryAddPolicy::Ordinary, GameExecutor::Unity, &[])
                .unwrap();
            let mut audience = ConversationAudience::player_to(CharacterId::Crazy);
            audience.targets = [ConversationSpeaker::Player].into();
            h.accept(
                RequestId(cause.0),
                token,
                TurnProposal::validated(response.full_text(), response.segments, effects),
                audience,
            )
            .unwrap();
            let mut t = h.timeline.lock().unwrap();
            let access = clock_snapshot(&mut t, 1250);
            if body.get("state_update").is_some() {
                assert_eq!(access["timed"]["lap_rest"]["decision"], "ask");
                assert_eq!(access["timed"]["lap_rest"]["until_ms"], 301250);
            }
            let mut request = operation(&access, "lap_rest");
            request["relationship_time_ms"] = json!(1250);
            assert!(t.player_access_command(&request).is_err());
        }
    }

    #[test]
    fn a_new_request_cannot_inherit_a_stale_pat_answer() {
        let mut h = handler();
        let first = observe(&h, true);
        let ctx = context(&mut h, first, Some("patting"));
        assert!(ctx.player_relationship_enabled());
        let second = observe(&h, true);
        let before = h.timeline.lock().unwrap().anchor();
        assert!(matches!(
            grant(&mut h, &ctx),
            Err(CharacterError::StaleState)
        ));
        assert_eq!(h.timeline.lock().unwrap().anchor(), before);
        let current = context(&mut h, second, Some("patting"));
        assert!(
            !current
                .player_relationship
                .state
                .permissions
                .contains_key("patting")
        );
    }
}
