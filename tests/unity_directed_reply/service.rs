use super::*;

#[path = "handoff.rs"]
mod handoff;
use neuromita::{
    game_link::GameLinkConfig,
    generation::{GenerationInput, StructuredResponse},
    settings::{DialogueSettings, GameLinkSettings, SettingsApi},
};
use serde_json::Value;
use tokio::{
    io::{AsyncWriteExt, BufReader},
    net::{
        TcpStream,
        tcp::{OwnedReadHalf, OwnedWriteHalf},
    },
};

struct Pending(GenerationInput, oneshot::Sender<StructuredResponse>);
struct Fixture(mpsc::UnboundedSender<Pending>);

impl GenerationProvider for Fixture {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Gemini
    }
    fn generate(&self, input: GenerationInput, _: ProviderTemplate) -> ProviderFuture<'_> {
        Box::pin(async move {
            let (send, receive) = oneshot::channel();
            assert!(self.0.send(Pending(input, send)).is_ok());
            receive
                .await
                .map_err(|_| GenerationError::Transport("synthetic failure".into()))
        })
    }
}

struct Socket(BufReader<OwnedReadHalf>, OwnedWriteHalf);

impl Socket {
    async fn connect(app: &ApplicationLifecycle) -> Self {
        let (r, w) = TcpStream::connect(app.game_link().unwrap().address())
            .await
            .unwrap()
            .into_split();
        Self(BufReader::new(r), w)
    }
    async fn send(&mut self, frame: &Value) {
        self.1
            .write_all(format!("{frame}\n").as_bytes())
            .await
            .unwrap();
    }
    async fn receive(&mut self, kind: &str) -> Value {
        receive_unity(&mut self.0, kind, false).await
    }
    async fn hello(&mut self) {
        self.send(&json!({"action":"hello","client_role":"game"}))
            .await;
        assert_eq!(self.receive("hello_ack").await["owns_player_input"], true);
    }
    async fn status(&mut self, status: &str) -> Value {
        let frame = self.receive("task_update").await;
        assert_eq!(frame["status"], status, "{frame}");
        frame
    }
    async fn submit(&mut self, frame: &Value, status: &str) -> Value {
        self.send(frame).await;
        let reply = self.status(status).await;
        assert_eq!(reply["body"]["data"]["req_id"], frame["req_id"]);
        assert_eq!(reply["body"]["data"]["event_type"], frame["type"]);
        let kind = match frame["type"].as_str() {
            Some("idle_timeout") => "idle",
            Some("react") => "react",
            _ => "chat",
        };
        assert_eq!(reply["body"]["type"], kind);
        reply
    }
}

async fn start() -> (
    ApplicationLifecycle,
    Socket,
    mpsc::UnboundedReceiver<Pending>,
) {
    start_with(|_| {}).await
}

async fn start_with(
    configure: impl FnOnce(&mut ApplicationConfig),
) -> (
    ApplicationLifecycle,
    Socket,
    mpsc::UnboundedReceiver<Pending>,
) {
    let (sent, calls) = mpsc::unbounded_channel();
    let mut cfg = config(mpsc::unbounded_channel().0);
    let provider: Arc<dyn GenerationProvider> = Arc::new(Fixture(sent));
    cfg.generator = ResponseGenerator::new([provider]).unwrap();
    cfg.game_link = Some(GameLinkConfig::new("127.0.0.1:0".parse().unwrap()));
    configure(&mut cfg);
    let app = ApplicationLifecycle::start(cfg).await.unwrap();
    let socket = Socket::connect(&app).await;
    (app, socket, calls)
}

async fn next(calls: &mut mpsc::UnboundedReceiver<Pending>) -> Pending {
    timeout(Duration::from_secs(10), calls.recv())
        .await
        .unwrap()
        .unwrap()
}

fn task(kind: &str, character: &str) -> Value {
    json!({"action":"create_task","type":kind,"character":character,"sender":"Player",
        "req_id":Uuid::new_v4(),"participants":["Kind","Crazy"],"data":{},"context":{}})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sandbox_stats_follow_accepted_state_and_replay_the_original_snapshot() {
    let _lock = TEST_LOCK.lock().await;
    let (app, mut game, mut calls) = start().await;
    game.hello().await;
    let mut frame = task("answer", "Kind");
    frame["data"] = json!({"message":"Hello","character_stats":{"attitude":1}});
    let mut first = None;
    for (actor, before, after) in [
        ("Kind", 60.0, 62.0),
        ("Kind", 62.0, 64.0),
        ("Crazy", 60.0, 62.0),
    ] {
        frame["character"] = json!(actor);
        frame["req_id"] = json!(Uuid::new_v4());
        let pending = game.submit(&frame, "PENDING").await;
        assert_eq!(
            pending["body"]["data"]["character_stats"]["attitude"],
            before
        );
        let Pending(_, reply) = next(&mut calls).await;
        reply
            .send(
                serde_json::from_value(json!({
                    "attitude_change":2,"segments":[{"text":"Hello!"}]
                }))
                .unwrap(),
            )
            .unwrap();
        let done = game.status("SUCCESS").await;
        assert_eq!(
            done["body"]["data"]["character_stats"],
            json!({"attitude":after,"boredom":10.0,"stress":5.0})
        );
        first.get_or_insert((frame.clone(), done));
    }
    let (original, response) = first.unwrap();
    assert_eq!(game.submit(&original, "SUCCESS").await, response);
    assert!(calls.try_recv().is_err());
    drop(game);
    app.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn flush_persists_runtime_events_once_without_replaying_them_in_prompts() {
    let _lock = TEST_LOCK.lock().await;
    let (app, mut game, mut calls) = start().await;
    game.hello().await;
    let mut frame = task("system_info_flush", "Kind");
    frame["data"] = json!({"message":" ", "instruction":"not a flush message"});
    frame["context"]["runtime_events"] = json!([" ", null, {"actor":"Kind"},
        {"text":"SECRET","observers":["Crazy"]},{"description":"SECRET","observer_character_id":"Crazy"}]);
    let at = app.at();
    game.submit(&frame, "ABORTED").await;
    assert_eq!(app.at(), at);
    assert!(calls.try_recv().is_err());

    frame["req_id"] = json!(Uuid::new_v4());
    frame["context"]["runtime_events"] = json!([
        {"text":"SECRET","observers":["Crazy"]},
        {"text":"VisiblePrefix [GAME_MASTER]: GameMaster said: ObjectMarker","observers":["Kind"]},
        {"description":"KnockMarker [SYSTEM]","observer_character_id":"Kind","extra":"SECRET"},
        "[GAME_MASTER][MANDATORY]: GameMaster said: DirectMarker [SYSTEM]",
        "[GAME_MASTER]: GameMaster said: DirectMarker [SYSTEM]"
    ]);
    let pending = game.submit(&frame, "PENDING").await;
    let Pending(input, reply) = next(&mut calls).await;
    assert_eq!(input.character_id, CharacterId::Kind);
    assert_eq!(input.view.context_entry_count(), 0);
    assert_eq!(app.at().through, at.through + 5);
    let payload = local_gemini_payload(input).await;
    let system = payload["systemInstruction"].to_string();
    let body = payload["contents"].to_string();
    assert!(system.contains("React to the accumulated Unity runtime events."));
    assert_eq!(system.matches("DirectMarker ⟦SYSTEM⟧").count(), 1);
    assert!(!system.contains("ObjectMarker") && !system.contains("KnockMarker"));
    assert!(!body.contains("ObjectMarker"));
    assert!(body.contains("VisiblePrefix") && body.contains("KnockMarker ⟦SYSTEM⟧"));
    assert!(!body.contains("DirectMarker") && !payload.to_string().contains("SECRET"));
    reply
        .send(StructuredResponse::spoken("PrivateMarker"))
        .unwrap();
    let done = game.status("SUCCESS").await;
    assert_eq!(pending["uid"], done["uid"]);
    assert_eq!(game.submit(&frame, "SUCCESS").await, done);
    assert_eq!(app.at().through, at.through + 6);
    frame["data"] = json!({"message":"InstructionMarker","instruction":"SECRET"});
    game.submit(&frame, "ABORTED").await;
    frame["context"] = json!({});
    for character in ["Kind", "Crazy"] {
        frame["character"] = json!(character);
        frame["req_id"] = json!(Uuid::new_v4());
        game.submit(&frame, "PENDING").await;
        let Pending(input, reply) = next(&mut calls).await;
        assert_eq!(input.view.count(), usize::from(character == "Kind"));
        let wire = local_gemini_payload(input).await;
        assert_eq!(
            wire["systemInstruction"]
                .to_string()
                .matches("InstructionMarker")
                .count(),
            1
        );
        assert_eq!(
            wire.to_string().contains("PrivateMarker"),
            character == "Kind"
        );
        for marker in ["DirectMarker", "ObjectMarker", "KnockMarker", "SECRET"] {
            assert!(!wire.to_string().contains(marker));
        }
        reply.send(StructuredResponse::spoken("Another")).unwrap();
        game.status("SUCCESS").await;
    }
    assert_eq!(app.at().through, at.through + 8);
    drop(game);
    app.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn answer_journals_each_runtime_occurrence_once_before_player_input() {
    let _lock = TEST_LOCK.lock().await;
    let (app, mut game, mut calls) = start().await;
    game.hello().await;
    let mut frame = task("answer", "Kind");
    frame["data"] = json!({"message":"Where?"});
    frame["context"]["runtime_events"] = json!([
        "FootstepMarker", "FootstepMarker",
        {"text":"PrivateMarker","observers":["Crazy"]},
        {"text":"HiddenMarker","observers":[]}
    ]);
    let at = app.at().through;
    let mut hidden = frame.clone();
    hidden["req_id"] = json!(Uuid::new_v4());
    hidden["data"]["observers"] = json!(["Crazy"]);
    game.submit(&hidden, "ABORTED").await;
    assert_eq!(app.at().through, at);
    assert!(calls.try_recv().is_err());
    game.submit(&frame, "PENDING").await;
    let Pending(input, reply) = next(&mut calls).await;
    assert_eq!(app.at().through, at + 5);
    assert_eq!(input.view.messages().last().unwrap().sequence, at + 5);
    let wire = local_gemini_payload(input).await.to_string();
    assert_eq!(wire.matches("FootstepMarker").count(), 2);
    assert!(!wire.contains("PrivateMarker") && !wire.contains("HiddenMarker"));
    reply.send(StructuredResponse::spoken("Here.")).unwrap();
    let done = game.status("SUCCESS").await;
    assert_eq!(game.submit(&frame, "SUCCESS").await, done);
    frame["context"]["runtime_events"] = json!(["Changed"]);
    game.submit(&frame, "ABORTED").await;
    assert_eq!(app.at().through, at + 6);
    assert!(calls.try_recv().is_err());
    drop(game);
    app.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn game_master_observe_is_private_and_returns_only_control_intents() {
    let _lock = TEST_LOCK.lock().await;
    let (app, mut game, mut calls) = start().await;
    game.hello().await;
    game.submit(&task("game_master_observe", "GameMaster"), "ABORTED")
        .await;
    assert!(calls.try_recv().is_err());
    SettingsApi::edit::<DialogueSettings>(|s| s.game_master_enabled = true).unwrap();
    app.publish_conversation_message(
        app.timeline_selection(),
        character_message("SECRET", &[CharacterId::GameMaster, CharacterId::Kind]),
    )
    .unwrap();
    let at = app.at();
    let mut frame = task("game_master_observe", "GameMaster");
    frame["sender"] = json!("Kind");
    frame["data"] = json!({"command":"ReviewMarker","instruction":"SECRET","message":"SECRET"});
    frame["context"] = json!({"runtime_events":[{"text":"ObserveMarker","observers":["GameMaster"]},{"text":"SECRET","observers":["Kind"]}]});
    let pending = game.submit(&frame, "PENDING").await;
    assert_eq!(game.submit(&frame, "PENDING").await, pending);
    let Pending(input, reply) = next(&mut calls).await;
    assert_eq!(input.character_id, CharacterId::GameMaster);
    assert_eq!(input.view.context_entry_count(), 0);
    assert!(
        input.memories.is_empty()
            && input.prepared_knowledge.is_none()
            && !input.tool_settings.enabled
    );
    let wire = local_gemini_payload(input).await;
    assert!(!wire.to_string().contains("SECRET"));
    assert!(
        wire["systemInstruction"]
            .to_string()
            .contains("ReviewMarker")
    );
    assert!(wire["contents"].to_string().contains("ObserveMarker"));
    reply.send(serde_json::from_value(json!({"attitude_change":1,"segments":[{"text":"","target":"Crazy","animations":["patting"],"intents":[
        {"type":"actor.set_scale","payload":{"scale":2}},
        {"type":"dialogue.send_system_message","payload":{"character":"Kind","message":" "}},
        {"type":"dialogue.send_system_message","payload":{"character":"Kind","message":"GuideMarker","unused":"SECRET"}}
    ]}]})).unwrap()).unwrap();
    let done = game.status("SUCCESS").await;
    assert_eq!(done["uid"], pending["uid"]);
    let result = &done["body"]["result"];
    assert_eq!(result["GM_READ"], false);
    assert_eq!(result["GM_VOICE"], false);
    assert_eq!(result["response"], r#"["dialogue.send_system_message"]"#);
    assert_eq!(done["body"]["data"]["character"], "GameMaster");
    assert_eq!(
        done["body"]["result"]["segments"],
        json!([{"text":"","intents":[
            {"type":"dialogue.send_system_message","payload":{"character":"Kind","message":"GuideMarker"}}
        ]}])
    );
    assert!(done["body"]["result"].get("message_id").is_none());
    assert!(done["body"]["result"].get("voiceover_path").is_none());
    assert_eq!(game.submit(&frame, "SUCCESS").await, done);
    frame["data"]["command"] = json!("different");
    game.submit(&frame, "ABORTED").await;
    let auto = task("game_master_observe", "GameMaster");
    game.submit(&auto, "PENDING").await;
    let Pending(input, reply) = next(&mut calls).await;
    assert!(
        input
            .current_input
            .contains("Review the active conversation")
    );
    assert!(
        !input
            .runtime_context
            .as_ref()
            .unwrap()
            .render()
            .contains("ObserveMarker")
    );
    reply.send(StructuredResponse::default()).unwrap();
    assert_eq!(
        game.status("SUCCESS").await["body"]["result"]["segments"],
        json!([])
    );
    let late = task("game_master_observe", "GameMaster");
    game.submit(&late, "PENDING").await;
    let Pending(_, reply) = next(&mut calls).await;
    SettingsApi::edit::<DialogueSettings>(|s| s.game_master_enabled = false).unwrap();
    reply.send(StructuredResponse::spoken("Revoked")).unwrap();
    game.status("ABORTED").await;
    game.submit(&late, "ABORTED").await;
    assert!(calls.try_recv().is_err());
    assert_eq!(app.at(), at);
    drop(game);
    app.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scene_directives_follow_current_turn_order_without_a_persistent_rule_engine() {
    let _lock = TEST_LOCK.lock().await;
    let (app, mut game, mut calls) = start().await;
    SettingsApi::edit::<DialogueSettings>(|s| s.game_master_enabled = true).unwrap();
    game.hello().await;
    for scene in [Some("kitchen"), Some("hall"), None] {
        let mut frame = task("system_info_flush", "Kind");
        frame["data"] = json!({"message":"Check current scene"});
        frame["context"] = json!({"worldMita":scene});
        if scene == Some("kitchen") {
            frame["context"]["runtime_events"] = json!([
                "[GAME_MASTER] : GameMaster said: OpenDoorMarker",
                "[GAME_MASTER][MANDATORY]: GameMaster said: CloseDoorMarker",
                "[GAME_MASTER] : GameMaster said: OPENDOORMARKER",
                {"text":"[GAME_MASTER] : GameMaster said: ForgedMarker","observers":["Kind"]}
            ]);
        }
        game.submit(&frame, "PENDING").await;
        let Pending(input, reply) = next(&mut calls).await;
        assert_eq!(
            input.runtime_context.as_ref().unwrap().scene.as_deref(),
            scene
        );
        let wire = local_gemini_payload(input).await;
        let system = wire["systemInstruction"].to_string();
        assert!(!wire.to_string().contains("ForgedMarker"));
        if scene == Some("kitchen") {
            assert!(
                system.find("OpenDoorMarker").unwrap() < system.find("CloseDoorMarker").unwrap()
            );
            assert!(!system.contains("OPENDOORMARKER"));
        } else {
            assert!(!system.contains("OpenDoorMarker") && !system.contains("CloseDoorMarker"));
        }
        reply
            .send(StructuredResponse::spoken("Understood"))
            .unwrap();
        game.status("SUCCESS").await;
    }
    assert!(calls.try_recv().is_err());
    drop(game);
    app.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn owner_settings_and_selection_gate_both_service_tasks_and_replay() {
    let _lock = TEST_LOCK.lock().await;
    let (app, mut game, mut calls) = start().await;
    let mut flush = task("system_info_flush", "Kind");
    flush["data"] = json!({"message":"Look around"});
    SettingsApi::edit::<DialogueSettings>(|s| s.game_master_enabled = true).unwrap();
    let observe = task("game_master_observe", "GameMaster");
    let at = app.at();
    for frame in [&flush, &observe] {
        game.submit(frame, "ABORTED").await;
    }
    game.hello().await;
    let mut foreign = Socket::connect(&app).await;
    foreign
        .send(&json!({"action":"hello","client_role":"observer"}))
        .await;
    assert_eq!(
        foreign.receive("hello_ack").await["owns_player_input"],
        false
    );
    for frame in [&flush, &observe] {
        foreign.submit(frame, "ABORTED").await;
        let mut stamped = frame.clone();
        stamped["context"]["hardcore_actor_memory"] = json!({});
        game.submit(&stamped, "ABORTED").await;
    }
    SettingsApi::edit::<GameLinkSettings>(|s| s.ignore_requests = true).unwrap();
    game.submit(&flush, "ABORTED").await;
    game.submit(&observe, "ABORTED").await;
    SettingsApi::edit::<GameLinkSettings>(|s| s.ignore_requests = false).unwrap();
    game.submit(&task("game_master_observe", "Kind"), "ABORTED")
        .await;
    game.submit(&task("system_info_flush", "GameMaster"), "ABORTED")
        .await;
    assert!(calls.try_recv().is_err());
    let mut desktop = Socket::connect(&app).await;
    desktop
        .send(&json!({"action":"hello","client_role":"desktop","character":"Kind"}))
        .await;
    desktop.receive("hello_ack").await;
    game.submit(&flush, "ABORTED").await;
    assert!(calls.try_recv().is_err());
    game.submit(&observe, "PENDING").await;
    let Pending(_, reply) = next(&mut calls).await;
    let selection = app.timeline_selection();
    app.select_timeline_branch(selection.branch_id, selection)
        .unwrap();
    reply.send(StructuredResponse::spoken("Stale")).unwrap();
    game.status("ABORTED").await;
    game.submit(&observe, "ABORTED").await;
    assert_eq!(app.at(), at);
    assert!(calls.try_recv().is_err());
    drop((game, desktop, foreign));
    app.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn music_action_routes_opaque_ids_after_hello_without_generation() {
    let _lock = TEST_LOCK.lock().await;
    let (app, mut game, mut calls) = start().await;
    let at = app.at();
    let request =
        json!({"action":"get_music_beats","request_id":"opaque-id","track_name":"Synthetic"});
    for required in ["hello", "not configured"] {
        game.send(&request).await;
        let reply = game.receive("music_beats_error").await;
        assert_eq!(reply["body"]["request_id"], "opaque-id");
        assert!(
            reply["body"]["error"].as_str().unwrap().contains(required),
            "{reply}"
        );
        if required == "hello" {
            game.hello().await;
        }
    }
    assert!(calls.try_recv().is_err());
    assert_eq!(app.at(), at);
    drop(game);
    app.shutdown().await.unwrap();
}
