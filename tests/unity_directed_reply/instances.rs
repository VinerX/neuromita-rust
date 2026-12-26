use super::*;
use std::sync::Arc;
use tokio::io::AsyncBufReadExt;

#[path = "first_encounter.rs"]
mod first_encounter;

#[path = "personal_sandbox.rs"]
mod personal_sandbox;

#[path = "private_history.rs"]
mod private_history;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_objective_stays_out_of_speech_and_silent_reactions_skip_voice() {
    use neuromita::settings::{SettingsApi, VoiceSettings};
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start_with_catalog(true).await;
    crate::enable_fixture_tts();
    SettingsApi::edit::<VoiceSettings>(|s| s.in_game = true).unwrap();
    let (a, b) = game.pair().await;
    for (actor, text) in [(&a, "No thanks"), (&b, "")] {
        let request = player(actor, 0, "Give me a task");
        let (task, call) = game.begin(&request).await;
        let mut response = neuromita::generation::StructuredResponse::spoken(text);
        response.segments[0].hint = Some("Find the notes".into());
        response.segments[0].emotions = vec!["angry".into()];
        call.reply.structured(response);
        let reply = receive_unity(&mut game.read, "task_update", true).await;
        assert_eq!(reply["uid"], task);
        assert_eq!(reply["status"], "SUCCESS", "{reply}");
        let result = &reply["body"]["result"];
        assert_eq!(result["response"], text);
        assert_eq!(result["segments"][0]["hint"], "Find the notes");
        if text.is_empty() {
            assert!(result.get("voiceover_path").is_none());
        } else {
            let path = result["voiceover_path"].as_str().unwrap();
            assert!(std::fs::read(path).unwrap().starts_with(b"RIFF"));
            std::fs::remove_file(path).unwrap();
        }
    }
    game.stop().await;
}

fn player(binding: &Value, epoch: u64, message: &str) -> Value {
    let mut request = turn(binding, epoch);
    request["data"]["message"] = json!(message);
    request
}

fn reaction(binding: &Value, epoch: u64, reason: &str) -> Value {
    let mut request = turn(binding, epoch);
    request["type"] = json!("react");
    request["data"] = json!({"reaction_events":[{"reason":reason}]});
    request
}

fn knowledge(call: &LlmCall, present: &[&str], absent: &[&str]) {
    let ctx = &call.context;
    let mut facts = vec![ctx.current_input.to_string()];
    facts.extend(
        ctx.view
            .messages()
            .into_iter()
            .map(|message| message.content),
    );
    facts.extend(
        ctx.view
            .world_events()
            .into_iter()
            .map(|event| json!(event.payload).to_string()),
    );
    let rendered = facts.join("\n");
    for marker in present {
        assert!(rendered.contains(marker), "missing {marker} in {rendered}");
    }
    for marker in absent {
        assert!(
            !rendered.contains(marker),
            "unexpected {marker} in {rendered}"
        );
    }
}

async fn next_packet(reader: &mut BufReader<OwnedReadHalf>) -> Value {
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let mut line = String::new();
            assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
            let frame: Value = serde_json::from_str(&line).unwrap();
            if frame["type"] != "loaded_settings" {
                return frame;
            }
        }
    })
    .await
    .expect("missing Hardcore response")
}

// Death can wake the task before the socket queues the timeline receipt.
// Both frames must arrive, and we release the provider only after the receipt.
pub(crate) async fn death_while_pending(
    reader: &mut BufReader<OwnedReadHalf>,
    writer: &mut OwnedWriteHalf,
    mut actor: Value,
    task: &Value,
    release: impl FnOnce(),
) {
    actor["action"] = json!("timeline");
    actor["command"] = json!("hardcore_actor_death");
    actor["protocol_version"] = json!(1);
    actor["operation_id"] = json!(uid());
    actor["req_id"] = json!(uid());
    writer
        .write_all(format!("{actor}\n").as_bytes())
        .await
        .unwrap();
    let first = next_packet(reader).await;
    let (receipt, early) = if first["type"] == "task_update" {
        (next_packet(reader).await, Some(first))
    } else {
        (first, None)
    };
    assert_eq!(receipt["type"], "timeline_result", "{receipt}");
    assert_eq!(receipt["req_id"], actor["req_id"]);
    assert_eq!(receipt["ok"], true, "{receipt}");
    assert_eq!(receipt["body"]["epoch"], 1);
    assert_eq!(receipt["body"]["actor_id"], actor["actor_id"]);
    assert_eq!(receipt["body"]["death_id"], actor["operation_id"]);
    release();
    let cancelled = match early {
        Some(frame) => frame,
        None => next_packet(reader).await,
    };
    assert_eq!(cancelled["type"], "task_update");
    assert_eq!(cancelled["uid"], *task);
    assert_eq!(cancelled["status"], "CANCELLED", "{cancelled}");
    assert_eq!(cancelled["body"]["uid"], *task);
    assert_eq!(cancelled["body"]["status"], "CANCELLED");
    assert_eq!(cancelled["body"]["result"], json!({}));
}

impl Game {
    async fn pair(&mut self) -> (Value, Value) {
        let run = self.ironman().await;
        let a = binding(&run, &Uuid::new_v4().to_string());
        let b = binding(&run, &Uuid::new_v4().to_string());
        for actor in [&a, &b, &a, &b] {
            let bound = self.ok("hardcore_actor_bind", actor.clone()).await;
            assert_eq!(bound["actor_id"], actor["actor_id"]);
            assert_eq!(bound["epoch"], 0);
        }
        (a, b)
    }

    async fn die(&mut self, actor: &Value) {
        let mut death = actor.clone();
        death["operation_id"] = json!(uid());
        let receipt = self.ok("hardcore_actor_death", death).await;
        assert_eq!(receipt["epoch"], 1);
        assert_eq!(receipt["actor_id"], actor["actor_id"]);
    }

    async fn poll_exact(&mut self, task: &Value, status: &str) -> Value {
        self.send(json!({"action":"get_task_status","task_uid":task,"req_id":uid()}))
            .await;
        let reply = next_packet(&mut self.read).await;
        if status == "error" {
            assert_eq!(reply["type"], "error", "{reply}");
            for key in ["data", "body", "result"] {
                assert!(reply.get(key).is_none());
            }
        } else {
            assert_eq!(reply["status"], status, "{reply}");
            assert_eq!(reply["uid"], *task);
            assert!(reply["data"].get("client_id").is_none());
        }
        reply
    }

    async fn finish_turn(
        &mut self,
        request: &Value,
        task: &Value,
        call: LlmCall,
        text: &str,
    ) -> Value {
        call.reply.send(Arc::from(text)).unwrap();
        let reply = receive_unity(&mut self.read, "task_update", true).await;
        assert_eq!(reply["uid"], *task);
        assert_eq!(reply["status"], "SUCCESS", "{reply}");
        assert_eq!(
            reply["body"]["data"]["hardcore_actor_memory"],
            request["context"]["hardcore_actor_memory"]
        );
        assert_eq!(reply["body"]["result"]["response"], text);
        assert_eq!(self.poll_exact(task, "SUCCESS").await, reply["body"]);
        reply
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn secondary_kind_keeps_private_answer_and_reaction_when_primary_dies() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start().await;
    let (a, b) = game.pair().await;

    let first = player(&a, 0, "OnlyAlphaQuestion");
    let (a_uid, call) = game.begin(&first).await;
    knowledge(&call, &["OnlyAlphaQuestion"], &[]);
    game.finish_turn(&first, &a_uid, call, "OnlyAlphaReply")
        .await;
    let second = player(&b, 0, "OnlyBetaQuestion");
    let (b_uid, call) = game.begin(&second).await;
    knowledge(
        &call,
        &["OnlyBetaQuestion"],
        &["OnlyAlphaQuestion", "OnlyAlphaReply"],
    );
    game.finish_turn(&second, &b_uid, call, "OnlyBetaReply")
        .await;

    let check = reaction(&a, 0, "OnlyAlphaEvent");
    let (a_event, call) = game.begin(&check).await;
    knowledge(
        &call,
        &["OnlyAlphaQuestion", "OnlyAlphaReply", "OnlyAlphaEvent"],
        &["OnlyBetaQuestion", "OnlyBetaReply"],
    );
    game.finish_turn(&check, &a_event, call, "OnlyAlphaReaction")
        .await;

    let reacting = reaction(&b, 0, "OnlyBetaEvent");
    let (b_event, call) = game.begin(&reacting).await;
    knowledge(
        &call,
        &["OnlyBetaQuestion", "OnlyBetaReply", "OnlyBetaEvent"],
        &[
            "OnlyAlphaQuestion",
            "OnlyAlphaReply",
            "OnlyAlphaEvent",
            "OnlyAlphaReaction",
        ],
    );
    game.die(&a).await;
    game.poll_exact(&a_uid, "error").await;
    game.poll_exact(&a_event, "error").await;
    game.blocked(first).await;
    game.poll_exact(&b_uid, "SUCCESS").await;
    game.poll_exact(&b_event, "PENDING").await;
    let response = game
        .finish_turn(&reacting, &b_event, call, "OnlyBetaReaction")
        .await;
    game.send(reacting.clone()).await;
    assert_eq!(
        receive_unity(&mut game.read, "task_update", false).await,
        response
    );

    let after = player(&b, 0, "OnlyBetaFollowup");
    let (b_after, call) = game.begin(&after).await;
    knowledge(
        &call,
        &[
            "OnlyBetaQuestion",
            "OnlyBetaReply",
            "OnlyBetaEvent",
            "OnlyBetaReaction",
            "OnlyBetaFollowup",
        ],
        &[
            "OnlyAlphaQuestion",
            "OnlyAlphaReply",
            "OnlyAlphaEvent",
            "OnlyAlphaReaction",
        ],
    );
    game.finish_turn(&after, &b_after, call, "OnlyBetaFinal")
        .await;
    game.die(&b).await;
    for (frame, task) in [(second, b_uid), (reacting, b_event), (after, b_after)] {
        game.poll_exact(&task, "error").await;
        game.blocked(frame).await;
    }
    game.blocked(player(&b, 0, "StaleQuestion")).await;
    game.blocked(reaction(&b, 0, "StaleEvent")).await;
    let reborn = player(&b, 1, "NewBetaQuestion");
    let (id, call) = game.begin(&reborn).await;
    knowledge(
        &call,
        &["NewBetaQuestion"],
        &[
            "OnlyBetaQuestion",
            "OnlyBetaReply",
            "OnlyBetaEvent",
            "OnlyBetaReaction",
            "OnlyBetaFollowup",
            "OnlyBetaFinal",
            "OnlyAlphaQuestion",
            "OnlyAlphaReply",
        ],
    );
    game.finish_turn(&reborn, &id, call, "NewBetaAnswer").await;
    game.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn secondary_kind_player_answer_replays_across_reconnect_and_own_death_revokes_pending_uid() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start().await;
    let (a, b) = game.pair().await;
    let answer = player(&b, 0, "PrivateBetaInput");
    let (id, call) = game.begin(&answer).await;
    let mut game = game.redial().await;
    game.poll_exact(&id, "error").await;
    let mut forged = player(&a, 0, "PrivateBetaInput");
    forged["req_id"] = answer["req_id"].clone();
    game.blocked(forged).await;
    game.poll_exact(&id, "error").await;
    game.send(answer.clone()).await;
    let replay = receive_unity(&mut game.read, "task_update", false).await;
    assert_eq!(replay["uid"], id);
    assert_eq!(replay["status"], "PENDING");
    assert_eq!(
        game.poll_exact(&id, "PENDING").await["data"]["hardcore_actor_memory"],
        answer["context"]["hardcore_actor_memory"]
    );
    game.die(&a).await;
    game.finish_turn(&answer, &id, call, "PrivateBetaResponse")
        .await;

    let fresh = player(&a, 1, "FreshAlphaInput");
    let (alpha, call) = game.begin(&fresh).await;
    knowledge(
        &call,
        &["FreshAlphaInput"],
        &["PrivateBetaInput", "PrivateBetaResponse"],
    );
    game.finish_turn(&fresh, &alpha, call, "FreshAlphaResponse")
        .await;

    let delayed = player(&b, 0, "ExpiredBetaInput");
    let (pending, late) = game.begin(&delayed).await;
    knowledge(
        &late,
        &["PrivateBetaInput", "PrivateBetaResponse"],
        &["FreshAlphaInput", "FreshAlphaResponse"],
    );
    death_while_pending(&mut game.read, &mut game.write, b.clone(), &pending, || {
        let _ = late.reply.send(Arc::from("ExpiredBetaResponse"));
    })
    .await;
    game.poll_exact(&pending, "error").await;
    game.poll_exact(&id, "error").await;
    game.poll_exact(&alpha, "SUCCESS").await;
    game.blocked(answer).await;
    game.blocked(delayed).await;
    let mut game = game.redial().await;
    game.poll_exact(&pending, "error").await;
    let reborn = player(&b, 1, "RebornBetaInput");
    let (task, call) = game.begin(&reborn).await;
    knowledge(
        &call,
        &["RebornBetaInput"],
        &[
            "PrivateBetaInput",
            "PrivateBetaResponse",
            "ExpiredBetaInput",
            "ExpiredBetaResponse",
            "FreshAlphaInput",
            "FreshAlphaResponse",
        ],
    );
    let payload = crate::local_gemini_payload(call.context.clone()).await;
    assert_eq!(payload.to_string().matches("[First Encounter]").count(), 1);
    game.finish_turn(&reborn, &task, call, "RebornBetaResponse")
        .await;

    let followup = player(&b, 1, "RebornBetaFollowup");
    let (task, call) = game.begin(&followup).await;
    knowledge(
        &call,
        &[
            "RebornBetaInput",
            "RebornBetaResponse",
            "RebornBetaFollowup",
        ],
        &[
            "PrivateBetaInput",
            "ExpiredBetaResponse",
            "FreshAlphaResponse",
        ],
    );
    let payload = crate::local_gemini_payload(call.context.clone()).await;
    assert!(!payload.to_string().contains("[First Encounter]"));
    game.finish_turn(&followup, &task, call, "RebornBetaSecondResponse")
        .await;

    game.blocked(player(&a, 0, "StaleAlphaInput")).await;
    let survivor = player(&a, 1, "SurvivorAlphaInput");
    let (task, call) = game.begin(&survivor).await;
    knowledge(
        &call,
        &[
            "FreshAlphaInput",
            "FreshAlphaResponse",
            "SurvivorAlphaInput",
        ],
        &[
            "ExpiredBetaInput",
            "ExpiredBetaResponse",
            "RebornBetaInput",
            "RebornBetaResponse",
        ],
    );
    let payload = crate::local_gemini_payload(call.context.clone()).await;
    assert!(!payload.to_string().contains("[First Encounter]"));
    game.finish_turn(&survivor, &task, call, "SurvivorAlphaResponse")
        .await;
    game.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn death_before_first_turn_binds_only_the_named_secondary_kind() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start().await;
    let run = game.ironman().await;
    let a = binding(&run, "first-kind");
    let b = binding(&run, "unseen-kind");
    game.ok("hardcore_actor_bind", a.clone()).await;
    let input = player(&a, 0, "PrimaryQuestion");
    let (active, call) = game.begin(&input).await;
    game.finish_turn(&input, &active, call, "PrimaryResponse")
        .await;
    game.blocked(turn(&b, 0)).await;
    let before = game.app.at();
    let mut death = b.clone();
    death["operation_id"] = json!(uid());
    let receipt = game.ok("hardcore_actor_death", death.clone()).await;
    assert_eq!(receipt["actor_id"], b["actor_id"]);
    assert_eq!(receipt["previous_epoch"], 0);
    assert_eq!(receipt["epoch"], 1);
    assert_eq!(
        game.ok("hardcore_actor_death", death.clone()).await,
        receipt
    );
    death["actor_id"] = a["actor_id"].clone();
    game.reject("hardcore_actor_death", death).await;
    assert_eq!(game.ok("hardcore_actor_bind", a.clone()).await["epoch"], 0);
    assert_eq!(game.ok("hardcore_actor_bind", b.clone()).await["epoch"], 1);
    assert_eq!(game.app.at(), before);
    game.poll_exact(&active, "SUCCESS").await;
    game.blocked(turn(&b, 0)).await;
    let fresh = player(&b, 1, "FirstBetaQuestion");
    let (task, call) = game.begin(&fresh).await;
    knowledge(
        &call,
        &["FirstBetaQuestion"],
        &["PrimaryQuestion", "PrimaryResponse"],
    );
    game.finish_turn(&fresh, &task, call, "FirstBetaReply")
        .await;
    game.stop().await;
}

// The template mailbox must not make one Kind wait for the other Kind's provider.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn simultaneous_kind_turns_complete_independently_in_reverse_order() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start().await;
    let (a, b) = game.pair().await;
    let first = player(&a, 0, "PrimaryPending");
    let second = player(&b, 0, "SiblingPending");
    let (first_uid, first_call) = game.begin(&first).await;
    let (second_uid, second_call) = game.begin(&second).await;
    assert_ne!(first_uid, second_uid);
    knowledge(&first_call, &["PrimaryPending"], &["SiblingPending"]);
    knowledge(&second_call, &["SiblingPending"], &["PrimaryPending"]);
    game.finish_turn(&second, &second_uid, second_call, "SiblingFinished")
        .await;
    game.poll_exact(&first_uid, "PENDING").await;
    game.finish_turn(&first, &first_uid, first_call, "PrimaryFinished")
        .await;
    let followup = reaction(&a, 0, "PrimaryAfter");
    let (uid, call) = game.begin(&followup).await;
    knowledge(
        &call,
        &["PrimaryPending", "PrimaryFinished", "PrimaryAfter"],
        &["SiblingPending", "SiblingFinished"],
    );
    game.finish_turn(&followup, &uid, call, "PrimaryFollowup")
        .await;
    game.stop().await;
}
