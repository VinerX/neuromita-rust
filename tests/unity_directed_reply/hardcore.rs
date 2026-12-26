use super::{ApplicationLifecycle, LlmCall, TEST_LOCK, TimelineConfig, config, receive_unity};
use neuromita::game_link::GameLinkConfig;
use serde_json::{Value, json};
use std::path::PathBuf;
use tokio::{
    io::{AsyncWriteExt, BufReader},
    net::{
        TcpStream,
        tcp::{OwnedReadHalf, OwnedWriteHalf},
    },
    sync::mpsc,
};
use uuid::Uuid;

#[path = "instances.rs"]
mod instances;
pub(super) use instances::death_while_pending;

pub(super) struct Database(PathBuf);

impl Database {
    pub(super) fn new() -> Self {
        let root = std::env::temp_dir().join(format!("nm-hardcore-{}", Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        Self(root)
    }
    pub(super) fn path(&self) -> PathBuf {
        self.0.join("timeline.sqlite")
    }
    fn sql(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.path()).unwrap()
    }
    async fn start(&self) -> Game {
        self.start_with_catalog(false).await
    }
    async fn start_with_catalog(&self, prompts: bool) -> Game {
        let (sent, calls) = mpsc::unbounded_channel();
        let mut cfg = config(sent);
        if prompts {
            struct ActorVoice;
            impl neuromita::voice::VoiceProvider for ActorVoice {
                fn synthesize(
                    &self,
                    text: std::sync::Arc<str>,
                    options: neuromita::voice::VoiceOptions,
                ) -> neuromita::voice::VoiceFuture<'_> {
                    Box::pin(async move {
                        match options.character {
                            Some(super::CharacterId::Crazy) => {
                                assert_eq!(&*text, "synthetic response")
                            }
                            Some(super::CharacterId::Kind) => assert_eq!(&*text, "No thanks"),
                            other => panic!("unexpected voice owner {other:?}"),
                        }
                        let samples = vec![12i16; 320];
                        let bytes = neuromita::audio::segment::SpeechSegment { samples }
                            .as_wav()
                            .unwrap();
                        Ok(neuromita::voice::AudioArtifact {
                            format: neuromita::voice::AudioFormat::Wave,
                            bytes: bytes.into(),
                        })
                    })
                }
            }
            cfg.voice = std::sync::Arc::new(ActorVoice);
            cfg.prompts = Some(std::sync::Arc::new(neuromita::prompts::PromptCatalog::new(
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Prompts"),
            )));
        }
        cfg.game_link = Some(GameLinkConfig::new("127.0.0.1:0".parse().unwrap()));
        cfg.timeline = TimelineConfig::Persistent {
            database: self.path(),
        };
        let app = ApplicationLifecycle::start(cfg).await.unwrap();
        Game::connect(app, calls).await
    }
}

impl Game {
    async fn redial(self) -> Self {
        self.redial_with(None).await
    }
    async fn redial_with(self, proof: Option<Value>) -> Self {
        let link = self.app.game_link().unwrap();
        let mut updates = link.observe_connections();
        drop(self.write);
        drop(self.read);
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while link.connected_sessions() != 0 {
                updates.changed().await.unwrap();
            }
        })
        .await
        .unwrap();
        Self::connect_with(self.app, self.calls, proof).await
    }
    async fn connect(app: ApplicationLifecycle, calls: mpsc::UnboundedReceiver<LlmCall>) -> Self {
        Self::connect_with(app, calls, None).await
    }
    async fn connect_with(
        app: ApplicationLifecycle,
        calls: mpsc::UnboundedReceiver<LlmCall>,
        proof: Option<Value>,
    ) -> Self {
        let (read, write) = TcpStream::connect(app.game_link().unwrap().address())
            .await
            .unwrap()
            .into_split();
        let mut game = Game {
            app,
            calls,
            read: BufReader::new(read),
            write,
        };
        let mut greeting = json!({"action":"hello","client_role":"game"});
        if let Some(proof) = proof {
            greeting["sandbox_retry"] = proof;
        }
        game.send(greeting).await;
        let hello = receive_unity(&mut game.read, "hello_ack", false).await;
        assert_eq!(hello["protocol_version"], 1);
        assert_eq!(hello["owns_player_input"], true);
        game
    }
}
impl Drop for Database {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Game {
    app: ApplicationLifecycle,
    calls: mpsc::UnboundedReceiver<LlmCall>,
    read: BufReader<OwnedReadHalf>,
    write: OwnedWriteHalf,
}

fn uid() -> String {
    Uuid::new_v4().simple().to_string()
}

fn snapshot(scene: &str, hex: &str) -> Value {
    json!({"snapshot_id":uid(),"version":1,"sha256":hex.repeat(64),"scene":scene})
}

impl Game {
    async fn send(&mut self, frame: Value) {
        self.write
            .write_all(format!("{frame}\n").as_bytes())
            .await
            .unwrap();
    }
    async fn request(&mut self, command: &str, mut fields: Value, ok: bool) -> Value {
        let request = uid();
        fields["req_id"] = json!(request);
        fields["action"] = json!("timeline");
        fields["command"] = json!(command);
        if fields.get("protocol_version").is_none() {
            fields["protocol_version"] = json!(1);
        }
        self.send(fields).await;
        let result = receive_unity(&mut self.read, "timeline_result", false).await;
        assert_eq!(result["req_id"], request);
        assert_eq!(result["protocol_version"], 1);
        assert_eq!(result["ok"], ok, "{command}: {result}");
        if !ok {
            assert_eq!(result["error"], "TimelineError");
        }
        result["body"].clone()
    }
    async fn ok(&mut self, command: &str, fields: Value) -> Value {
        self.request(command, fields, true).await
    }
    async fn reject(&mut self, command: &str, fields: Value) {
        self.request(command, fields, false).await;
    }
    async fn ready(&mut self) -> Value {
        self.ok("hardcore_readiness", json!({})).await
    }
    async fn finish(&mut self, op: &Value) -> Value {
        for (command, state) in [("commit", "committed"), ("ack", "complete")] {
            let response = self
                .ok(command, json!({"operation_id":op["operation_id"]}))
                .await;
            assert_eq!(response["state"], state);
            assert_eq!(response["target_session_id"], op["target_session_id"]);
            assert_eq!(response["target_branch_id"], op["target_branch_id"]);
            assert_eq!(response["target"]["snapshot"], op["target"]["snapshot"]);
        }
        let status = self
            .ok("status", json!({"operation_id":op["operation_id"]}))
            .await;
        assert_eq!(status["state"], "complete");
        status
    }
    async fn transition(&mut self, fields: Value) -> Value {
        let op = self.ok("prepare", fields).await;
        self.finish(&op).await
    }
    async fn ironman(&mut self) -> Value {
        let ready = self.ready().await;
        self.transition(json!({"operation_id":uid(),"expected_branch_id":ready["active_branch_id"],
            "kind":"hardcore_new","snapshot":snapshot("KindHouse","a"),"initial_world":snapshot("CappieHouse","b")})).await
    }
    async fn stop(mut self) {
        assert!(self.calls.try_recv().is_err(), "unexpected generation");
        drop(self.write);
        drop(self.read);
        self.app.shutdown().await.unwrap();
    }
}

fn binding(op: &Value, actor: &str) -> Value {
    json!({"session_id":op["target_session_id"],"expected_branch_id":op["target_branch_id"],
        "actor_id":actor,"template_id":"Kind"})
}

async fn failed_sandbox_turn(game: &mut Game) -> (Value, Uuid, Uuid) {
    let request = json!({
        "action":"create_task","req_id":"player:retry","type":"answer",
        "character":"Kind","sender":"Player","participants":["Kind"],
        "data":{"message":"Do you hear me?"},"context":{}
    });
    let (session, failed_id) = fail_generation(game, &request).await;
    (request, session, failed_id)
}

async fn fail_generation(game: &mut Game, request: &Value) -> (Uuid, Uuid) {
    let (uid, call) = game.begin(request).await;
    drop(call);
    let failed = loop {
        tokio::select! {
            frame = receive_unity(&mut game.read, "task_update", true) => break frame,
            call = game.calls.recv() => drop(call.unwrap()),
        }
    };
    assert_eq!(failed["status"], "FAILED_ON_GENERATION", "{failed}");
    let failed_id = Uuid::parse_str(uid.as_str().unwrap()).unwrap();
    let session = Uuid::parse_str(failed["body"]["data"]["client_id"].as_str().unwrap()).unwrap();
    (session, failed_id)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sandbox_retry_recovers_undelivered_gift_after_server_restart() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start_with_catalog(true).await;
    let (request, failed, attempt, call) = retry_gift(&mut game).await;
    let token = &request["data"]["player_gift_offer_id"];
    let game = game.redial().await;
    decline_gift(call, token);
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let committed: bool = db.sql().query_row(
                "SELECT EXISTS(SELECT 1 FROM timeline_unity_player_tasks WHERE terminal_json != '')",
                [], |row| row.get(0),
            ).unwrap();
            if committed { break; }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }).await.expect("retry never reached the durable journal");
    game.stop().await;

    let mut game = db.start_with_catalog(true).await;
    let mut different = request.clone();
    different["data"]["player_gift_offer_id"] = json!(uid());
    game.send(different).await;
    let rejected = receive_unity(&mut game.read, "task_update", false).await;
    assert_eq!(rejected["status"], "ABORTED", "{rejected}");
    assert_ne!(rejected["uid"], json!(attempt));
    assert!(rejected["body"]["result"].get("segments").is_none());
    game.send(request.clone()).await;
    let reply = receive_unity(&mut game.read, "task_update", false).await;
    assert_eq!(reply["status"], "SUCCESS", "{reply}");
    assert_ne!(reply["uid"], json!(failed));
    assert_eq!(reply["uid"], json!(attempt));
    assert_eq!(reply["body"]["data"]["req_id"], request["req_id"]);
    assert_eq!(
        &reply["body"]["result"]["segments"][0]["intents"][0]["payload"]["offer_id"],
        token
    );
    game.stop().await;
}

async fn retry_gift(game: &mut Game) -> (Value, Uuid, Uuid, LlmCall) {
    let token = uid();
    let request = json!({
        "action":"create_task","req_id":uid(),"type":"answer",
        "character":"Kind","sender":"Player","participants":["Kind"],
        "data":{"message":"Would you like this?", "player_gift_offer_id":token},"context":{}
    });
    let (session, failed) = fail_generation(game, &request).await;
    let attempt = game
        .app
        .game_link()
        .unwrap()
        .retry_unity_reply(session, failed)
        .unwrap();
    let pending = receive_unity(&mut game.read, "task_update", false).await;
    assert_eq!(pending["uid"], json!(attempt));
    let call = tokio::time::timeout(std::time::Duration::from_secs(10), game.calls.recv())
        .await
        .unwrap()
        .unwrap();
    (request, failed, attempt, call)
}

fn decline_gift(call: LlmCall, token: &Value) {
    let mut decision = neuromita::generation::StructuredResponse::spoken("No thanks");
    decision.segments[0].intents.push(
        serde_json::from_value(json!({
            "type":"inventory.respond_to_mita_offer","payload":{"offer_id":token,"accept":false}
        }))
        .unwrap(),
    );
    call.reply.structured(decision);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sandbox_retry_voice_and_gift_receipt_follow_the_attempt_after_reconnect() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start_with_catalog(true).await;
    crate::enable_fixture_tts();
    neuromita::settings::SettingsApi::edit::<neuromita::settings::VoiceSettings>(|s| {
        s.in_game = true;
        s.in_launcher = false;
    })
    .unwrap();
    let (request, failed, attempt, call) = retry_gift(&mut game).await;
    let token = request["data"]["player_gift_offer_id"].clone();
    decline_gift(call, &token);
    let reply = receive_unity(&mut game.read, "task_update", true).await;
    assert_eq!(reply["status"], "SUCCESS", "{reply}");
    let result = &reply["body"]["result"];
    assert_eq!(
        result["segments"][0]["intents"][0]["payload"]["offer_id"],
        token
    );
    let audio = result["voiceover_path"].as_str().unwrap();
    assert!(std::fs::read(audio).unwrap().starts_with(b"RIFF"));
    let ack = |turn| {
        json!({"action":"action_receipt","character":"Kind",
        "data":{"turn_uid":turn,"receipts":[{"segment":0,"index":0,"field":"intents","seq":1,"status":"applied"}]}})
    };
    game.send(ack(failed)).await;
    let denied = receive_unity(&mut game.read, "error", false).await;
    assert!(denied.to_string().contains("action_receipt_rejected"));
    game.send(ack(attempt)).await;
    assert_eq!(
        receive_unity(&mut game.read, "action_receipt_ack", false).await["stored"],
        1
    );
    let mut game = game.redial().await;
    game.send(request.clone()).await;
    let replay = receive_unity(&mut game.read, "task_update", true).await;
    assert_eq!(replay["uid"], json!(attempt));
    assert_eq!(replay["body"]["result"], *result);
    game.send(ack(attempt)).await;
    assert_eq!(
        receive_unity(&mut game.read, "action_receipt_ack", false).await["stored"],
        0
    );
    std::fs::remove_file(audio).unwrap();
    game.send(request).await;
    let no_audio = receive_unity(&mut game.read, "task_update", true).await;
    assert!(no_audio["body"]["result"].get("voiceover_path").is_none());
    assert_eq!(no_audio["body"]["result"]["response"], "No thanks");
    game.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sandbox_retry_moves_only_after_the_new_client_confirms_the_exact_turn() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start().await;
    let (request, origin, failed) = failed_sandbox_turn(&mut game).await;
    let link = game.app.game_link().unwrap().clone();
    let retry = link.observe_unity_retry();
    let mut game = game.redial().await;
    assert!(retry.borrow().is_none());
    let mut altered = request.clone();
    altered["data"]["message"] = json!("Another turn");
    game.send(altered).await;
    let rejected = receive_unity(&mut game.read, "task_update", true).await;
    assert_eq!(rejected["status"], "ABORTED");
    assert!(retry.borrow().is_none());

    game.send(request.clone()).await;
    let replay = receive_unity(&mut game.read, "task_update", true).await;
    assert_eq!(replay["uid"], json!(failed));
    assert_eq!(replay["status"], "FAILED_ON_GENERATION");
    let recipient = Uuid::parse_str(replay["body"]["data"]["client_id"].as_str().unwrap()).unwrap();
    assert_ne!(recipient, origin);
    assert_eq!(
        *retry.borrow(),
        Some(neuromita::game_link::UnityRetry {
            origin,
            recipient,
            failed,
            restored_character: None
        })
    );
    assert!(game.calls.try_recv().is_err());
    assert!(link.retry_unity_reply(origin, failed).is_err());
    let attempt = link.retry_unity_reply(recipient, failed).unwrap();
    assert!(link.retry_unity_reply(recipient, failed).is_err());
    let pending = receive_unity(&mut game.read, "task_update", false).await;
    assert_eq!(pending["uid"], json!(attempt));
    let call = tokio::time::timeout(std::time::Duration::from_secs(10), game.calls.recv())
        .await
        .unwrap()
        .unwrap();
    call.reply.send("After reconnect".into()).unwrap();
    let reply = receive_unity(&mut game.read, "task_update", true).await;
    assert_eq!(reply["status"], "SUCCESS", "{reply}");
    assert_eq!(reply["body"]["data"]["req_id"], request["req_id"]);
    assert_eq!(
        reply["body"]["data"]["client_id"],
        replay["body"]["data"]["client_id"]
    );
    assert!(retry.borrow().is_none());
    game.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sandbox_retry_cannot_be_revived_by_replaying_a_superseded_failure() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start().await;
    let (request, _, failed) = failed_sandbox_turn(&mut game).await;
    let mut next = request.clone();
    next["req_id"] = json!(uid());
    next["data"]["message"] = json!("A newer turn");
    game.accepted(&next).await;
    let mut game = game.redial().await;
    game.send(request).await;
    let replay = receive_unity(&mut game.read, "task_update", true).await;
    assert_eq!(replay["uid"], json!(failed));
    let recipient = Uuid::parse_str(replay["body"]["data"]["client_id"].as_str().unwrap()).unwrap();
    let link = game.app.game_link().unwrap();
    assert!(link.observe_unity_retry().borrow().is_none());
    assert!(link.retry_unity_reply(recipient, failed).is_err());
    game.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sandbox_retry_hello_confirms_all_identifiers_without_replaying_the_turn() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start().await;
    let (request, origin, failed) = failed_sandbox_turn(&mut game).await;
    let link = game.app.game_link().unwrap().clone();
    let mut updates = link.observe_unity_retry();
    let proof = json!({"req_id":request["req_id"],"origin":origin,"failed":failed});
    for field in ["origin", "failed", "req_id"] {
        let mut stale = proof.clone();
        stale[field] = json!(uid());
        game = game.redial_with(Some(stale)).await;
        game.ready().await;
        assert!(updates.borrow().is_none(), "{field}");
    }
    game = game.redial().await;
    game.send(json!({"action":"hello","client_role":"game","sandbox_retry":proof}))
        .await;
    let binding = *tokio::time::timeout(
        std::time::Duration::from_secs(5),
        updates.wait_for(Option::is_some),
    )
    .await
    .unwrap()
    .unwrap();
    let binding = binding.unwrap();
    assert_eq!((binding.origin, binding.failed), (origin, failed));
    assert_ne!(binding.recipient, origin);
    game = game.redial_with(Some(proof.clone())).await;
    game.ready().await;
    assert_ne!(updates.borrow().unwrap().recipient, binding.recipient);
    assert!(game.calls.try_recv().is_err());
    assert!(link.retry_unity_reply(origin, failed).is_err());
    game.stop().await;
    let mut game = db.start().await.redial_with(Some(proof)).await;
    game.ready().await;
    assert!(
        game.app
            .game_link()
            .unwrap()
            .observe_unity_retry()
            .borrow()
            .is_none()
    );
    game.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sandbox_retry_after_restart_needs_exact_live_packet_and_explicit_click() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start_with_catalog(true).await;
    let request = json!({
        "action":"create_task","req_id":"player:restore","type":"answer",
        "character":"Kind","sender":"Player","participants":["Kind"],
        "data":{"message":"Can you hear me?"},
        "context":{"worldMita":"KindHouse","worldPlayer":"KindHouse",
            "world_state":"RESTORE_WORLD_MARKER",
            "skills_catalog":[{"id":"door","title":"Door","description":"Open door","body":"RESTORE_DOOR_MARKER"}]}
    });
    let (origin, failed) = fail_generation(&mut game, &request).await;
    game.stop().await;
    let proof =
        json!({"req_id":request["req_id"],"origin":origin,"failed":failed,"original_task":request});
    let mut game = db.start_with_catalog(true).await;
    let link = game.app.game_link().unwrap().clone();
    let updates = link.observe_unity_retry();
    for field in [
        "/origin",
        "/failed",
        "/original_task/context/worldMita",
        "/original_task/context/skills_catalog/0/body",
        "/original_task/data/message",
    ] {
        let mut stale = proof.clone();
        *stale.pointer_mut(field).unwrap() = json!(uid());
        game = game.redial_with(Some(stale)).await;
        game.ready().await;
        assert!(updates.borrow().is_none(), "{field}");
        assert!(game.calls.try_recv().is_err());
    }
    game = game.redial_with(Some(proof.clone())).await;
    game.ready().await;
    let binding = updates.borrow().expect("restore failed turn");
    assert_eq!(
        binding.restored_character,
        Some(neuromita::character::CharacterId::Kind)
    );
    assert_eq!((binding.origin, binding.failed), (origin, failed));
    assert!(game.calls.try_recv().is_err());
    let attempt = link.retry_unity_reply(binding.recipient, failed).unwrap();
    assert!(link.retry_unity_reply(binding.recipient, failed).is_err());
    let call = tokio::time::timeout(std::time::Duration::from_secs(10), game.calls.recv())
        .await
        .unwrap()
        .unwrap();
    let restored = call.context.runtime_context.as_ref().unwrap();
    assert_eq!(
        restored.executor,
        neuromita::game_context::GameExecutor::Unity
    );
    assert_eq!(restored.scene.as_deref(), Some("KindHouse"));
    assert_eq!(
        restored.skills,
        serde_json::from_value::<neuromita::game_context::GameSkills>(
            request["context"]["skills_catalog"].clone()
        )
        .unwrap()
    );
    assert!(restored.current_observation.is_none());
    let payload = super::local_gemini_payload(call.context).await.to_string();
    assert!(payload.contains("RESTORE_WORLD_MARKER"));
    call.reply.send("Yes.".into()).unwrap();
    let reply = receive_unity(&mut game.read, "task_update", true).await;
    assert_eq!(reply["status"], "SUCCESS");
    assert_eq!(reply["uid"], json!(attempt));
    game.stop().await;
    let mut game = db
        .start_with_catalog(true)
        .await
        .redial_with(Some(proof))
        .await;
    game.ready().await;
    assert!(
        game.app
            .game_link()
            .unwrap()
            .observe_unity_retry()
            .borrow()
            .is_none()
    );
    assert!(game.calls.try_recv().is_err());
    game.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sandbox_retry_restart_rejects_expired_or_superseded_failure_without_leaking_checkpoint() {
    let _lock = TEST_LOCK.lock().await;
    for expired in [true, false] {
        let db = Database::new();
        let mut game = db.start().await;
        let request = json!({
            "action":"create_task","req_id":"player:old","type":"answer",
            "character":"Kind","sender":"Player","participants":["Kind"],
            "data":{"message":"Are you there?"},"context":{"worldMita":"KindHouse"}
        });
        let (origin, failed) = fail_generation(&mut game, &request).await;
        if !expired {
            let mut next = request.clone();
            next["req_id"] = json!(uid());
            next["data"]["message"] = json!("Another turn");
            game.accepted(&next).await;
        }
        game.stop().await;
        if expired {
            assert_eq!(db.sql().execute(
                "UPDATE timeline_unity_player_tasks SET terminal_json=json_set(terminal_json,'$._retry_checkpoint.time_ms',0)",
                [],
            ).unwrap(), 1);
        }
        let proof = json!({"req_id":request["req_id"],"origin":origin,"failed":failed,"original_task":request});
        let mut game = db.start().await.redial_with(Some(proof)).await;
        game.ready().await;
        assert!(
            game.app
                .game_link()
                .unwrap()
                .observe_unity_retry()
                .borrow()
                .is_none()
        );
        game.send(request).await;
        let replay = receive_unity(&mut game.read, "task_update", true).await;
        assert_eq!(replay["uid"], json!(failed));
        assert!(replay.get("_retry_checkpoint").is_none());
        assert!(game.calls.try_recv().is_err());
        game.stop().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sandbox_retry_rejects_reconnect_and_switch_to_hardcore() {
    let _lock = TEST_LOCK.lock().await;
    for reconnect in [true, false] {
        let db = Database::new();
        let mut game = db.start().await;
        let (_, session, failed_id) = failed_sandbox_turn(&mut game).await;
        let link = game.app.game_link().unwrap().clone();
        if reconnect {
            game = game.redial().await;
        } else {
            game.ironman().await;
        }
        assert_eq!(*link.observe_unity_retry().borrow(), None);
        assert!(link.retry_unity_reply(session, failed_id).is_err());
        game.stop().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sandbox_interrupted_retry_cannot_restart_generation_on_duplicate_delivery() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start_with_catalog(true).await;
    let (request, session, failed) = failed_sandbox_turn(&mut game).await;
    let attempt = game
        .app
        .game_link()
        .unwrap()
        .retry_unity_reply(session, failed)
        .unwrap();
    let pending = receive_unity(&mut game.read, "task_update", false).await;
    assert_eq!(pending["uid"], json!(attempt));
    drop(
        tokio::time::timeout(std::time::Duration::from_secs(10), game.calls.recv())
            .await
            .unwrap()
            .unwrap(),
    );
    let error = receive_unity(&mut game.read, "task_update", true).await;
    assert_eq!(error["status"], "FAILED_ON_GENERATION");
    game.stop().await;

    // Interrupted between the durable claim and the final receipt, with no accepted reply.
    assert_eq!(
        db.sql()
            .execute(
                "UPDATE timeline_unity_player_tasks SET terminal_json='' WHERE request_id IN
         (SELECT request_id FROM timeline_unity_retry_attempts WHERE attempt_id=?)",
                [attempt.to_string()],
            )
            .unwrap(),
        1
    );
    for _ in 0..2 {
        let mut game = db.start_with_catalog(true).await;
        game.send(request.clone()).await;
        let receipt = receive_unity(&mut game.read, "task_update", false).await;
        assert_eq!(receipt["status"], "CANCELLED", "{receipt}");
        assert_eq!(receipt["uid"], json!(attempt));
        assert_eq!(receipt["body"]["data"]["req_id"], request["req_id"]);
        assert!(receipt["body"]["result"].get("segments").is_none());
        assert!(game.calls.try_recv().is_err());
        assert!(
            game.app
                .game_link()
                .unwrap()
                .observe_unity_retry()
                .borrow()
                .is_none()
        );
        game.stop().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sandbox_explicit_retry_is_single_use_and_recovers_accepted_attempt() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start_with_catalog(true).await;
    let (request, session, failed_id) = failed_sandbox_turn(&mut game).await;
    let memory_count = || {
        db.sql().query_row(
        "SELECT count(*) FROM timeline_events WHERE json_extract(fact_json,'$.draft.kind')='CharacterMemoryChanged'",
        [], |row| row.get::<_, i64>(0),
    ).unwrap()
    };
    let initialized = memory_count();
    assert!(
        initialized > 0,
        "exercise bundled first-contact initialization"
    );
    let link = game.app.game_link().unwrap().clone();
    let availability = link.observe_unity_retry();
    assert_eq!(
        *availability.borrow(),
        Some(neuromita::game_link::UnityRetry {
            origin: session,
            recipient: session,
            failed: failed_id,
            restored_character: None,
        })
    );
    assert!(link.retry_unity_reply(Uuid::new_v4(), failed_id).is_err());
    let attempt = link.retry_unity_reply(session, failed_id).unwrap();
    assert_ne!(attempt, failed_id);
    assert_eq!(*availability.borrow(), None);
    assert!(link.retry_unity_reply(session, failed_id).is_err());
    assert!(link.retry_unity_reply(session, attempt).is_err());
    let pending = receive_unity(&mut game.read, "task_update", false).await;
    assert_eq!(pending["uid"], json!(attempt));
    assert_eq!(
        pending["body"]["data"]["unity_retry_message_id"],
        "in:player:retry"
    );
    let retry = tokio::time::timeout(std::time::Duration::from_secs(10), game.calls.recv())
        .await
        .unwrap()
        .unwrap();
    retry.reply.send("Yes, I hear you.".into()).unwrap();
    let success = receive_unity(&mut game.read, "task_update", true).await;
    assert_eq!(success["status"], "SUCCESS", "{success}");
    assert_eq!(success["uid"], json!(attempt));
    assert_eq!(
        memory_count(),
        initialized,
        "retry duplicated initial memories"
    );
    assert_eq!(success["body"]["data"]["req_id"], request["req_id"]);
    assert!(link.retry_unity_reply(session, attempt).is_err());
    game.send(request.clone()).await;
    let repeated = receive_unity(&mut game.read, "task_update", true).await;
    assert_eq!(repeated["uid"], success["uid"]);
    game.stop().await;
    assert!(link.retry_unity_reply(session, failed_id).is_err());
    for kind in ["PlayerMessage", "CharacterMessage"] {
        let count: i64 = db.sql().query_row(
            "SELECT count(*) FROM timeline_events WHERE json_extract(fact_json,'$.draft.kind')=?",
            [kind], |row| row.get(0),
        ).unwrap();
        assert_eq!(count, 1, "{kind}");
    }
    let mut game = db.start().await;
    game.send(request.clone()).await;
    let persisted = receive_unity(&mut game.read, "task_update", true).await;
    assert_eq!(persisted["uid"], success["uid"]);
    assert_eq!(persisted["status"], "SUCCESS");
    game.stop().await;

    assert_eq!(
        db.sql()
            .execute(
                "UPDATE timeline_unity_player_tasks SET terminal_json=''",
                []
            )
            .unwrap(),
        1
    );
    let mut game = db.start().await;
    game.send(request).await;
    let recovered = receive_unity(&mut game.read, "task_update", true).await;
    assert_eq!(recovered["status"], "SUCCESS", "{recovered}");
    assert_eq!(recovered["uid"], success["uid"]);
    assert_eq!(
        recovered["body"]["result"]["segments"],
        success["body"]["result"]["segments"]
    );
    game.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sandbox_recovery_preserves_wire_identity_without_generating_twice() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start().await;
    let request = json!({
        "action":"create_task","req_id":"player:turn-19","type":"answer",
        "character":"Kind","sender":"Player","participants":["Kind"],
        "data":{"message":"Can you hear me?"},"context":{}
    });
    let accepted = game.accepted(&request).await;
    assert_eq!(
        accepted["body"]["data"]["unity_retry_message_id"],
        "in:player:turn-19"
    );
    game.stop().await;

    // Simulate interruption after the reply commit but before the delivery receipt.
    assert_eq!(
        db.sql()
            .execute(
                "UPDATE timeline_unity_player_tasks SET terminal_json='' WHERE terminal_json<>''",
                [],
            )
            .unwrap(),
        1
    );
    let mut game = db.start().await;
    game.send(request.clone()).await;
    let recovered = receive_unity(&mut game.read, "task_update", true).await;
    assert_eq!(recovered["status"], "SUCCESS", "{recovered}");
    assert_eq!(recovered["body"]["data"]["req_id"], request["req_id"]);
    assert_eq!(
        recovered["body"]["data"]["unity_retry_message_id"],
        "in:player:turn-19"
    );
    assert_eq!(
        recovered["body"]["result"]["segments"],
        accepted["body"]["result"]["segments"]
    );
    game.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn corrupted_epoch_blocks_readiness_and_actor_access() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start().await;
    let run = game.ironman().await;
    let actor = binding(&run, "kind-1");
    assert_eq!(
        game.ok("hardcore_actor_bind", actor.clone()).await["epoch"],
        0
    );
    db.sql()
        .execute(
            "UPDATE timeline_unity_hardcore_actors SET epoch=1 WHERE actor_id='kind-1'",
            [],
        )
        .unwrap();
    let status = game.ready().await;
    game.stop().await;
    assert_eq!(status["memory_state"], "unknown", "{status}");
    let mut game = db.start().await;
    game.reject("hardcore_actor_bind", actor).await;
    game.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn menu_receipt_cannot_confirm_a_later_checkpoint_with_identical_bytes() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start().await;
    let ready = game.ready().await;
    let snapshot_a = snapshot("KindHouse", "a");
    let checkpoint = || json!({"kind":"checkpoint","operation_id":uid(),"expected_branch_id":ready["active_branch_id"],"snapshot":snapshot_a});
    let first = game.transition(checkpoint()).await;
    let second = game.transition(checkpoint()).await;
    assert_ne!(
        first["target"]["checkpoint_id"],
        second["target"]["checkpoint_id"]
    );
    let mut menu = json!({"kind":"hardcore_new","operation_id":uid(),"expected_branch_id":ready["active_branch_id"],
        "expected_source_session_id":ready["active_session_id"],"source_kind":"confirmed_menu_archive",
        "source_operation_id":first["operation_id"],"snapshot":snapshot_a,"initial_world":snapshot("CappieHouse","b")});
    let result = game.ok("catalog", json!({})).await;
    game.reject("prepare", menu.clone()).await;
    assert_eq!(game.ok("catalog", json!({})).await, result);
    menu["source_operation_id"] = second["operation_id"].clone();
    game.transition(menu).await;
    game.stop().await;
}

fn current_branch<'a>(catalog: &'a Value, branch: &Value) -> &'a Value {
    catalog["branches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["branch_id"] == *branch)
        .unwrap()
}

impl Game {
    // Observe the durable decision independently, then discard the socket
    // without consuming the response. Recovery only has the operation ID.
    async fn lose_response(mut self, db: &Database, command: &str, operation: &Value, state: &str) {
        self.send(
            json!({"action":"timeline","protocol_version":1,"req_id":uid(),
            "command":command,"operation_id":operation}),
        )
        .await;
        let conn = db.sql();
        tokio::time::timeout(std::time::Duration::from_secs(10),async {
            loop {
                let persisted:String=conn.query_row(
                    "SELECT json_extract(receipt_json,'$.state') FROM timeline_unity_transitions WHERE operation_id=?",
                    [operation.as_str().unwrap()],|row|row.get(0)).unwrap();
                if persisted==state {break;}
                tokio::task::yield_now().await;
            }
        }).await.unwrap();
        drop(conn);
        self.stop().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lost_commit_and_ack_recover_one_run_and_preserve_both_sandbox_houses() {
    use neuromita::settings::{GameLinkSettings, SettingsApi};
    let _lock = TEST_LOCK.lock().await;
    for (house, other) in [("KindHouse", "CappieHouse"), ("CappieHouse", "KindHouse")] {
        let db = Database::new();
        let mut game = db.start().await;
        game.reject("hardcore_readiness", json!({"protocol_version":2}))
            .await;
        let sandbox = game.ready().await;
        assert_eq!(sandbox["contract_version"], 1);
        assert_eq!(sandbox["active_mode"], "sandbox");
        assert_eq!(sandbox["memory_state"], "ready");
        assert_eq!(sandbox["capabilities"]["exact_player_gameplay"], true);
        SettingsApi::edit::<GameLinkSettings>(|settings| settings.ignore_requests = true).unwrap();
        assert_eq!(
            game.ready().await["capabilities"]["exact_player_gameplay"],
            false
        );
        SettingsApi::edit::<GameLinkSettings>(|settings| settings.ignore_requests = false).unwrap();
        let root = &sandbox["active_branch_id"];
        let initial = snapshot(house, "a");
        let archive = game
            .transition(json!({"kind":"checkpoint","operation_id":uid(),
            "expected_branch_id":root,"snapshot":initial}))
            .await;
        game.app
            .publish_conversation_message(
                game.app.timeline_selection(),
                super::character_message("later sandbox event", &[super::CharacterId::Kind]),
            )
            .unwrap();
        let before = game.app.at();
        let new_run = json!({"kind":"hardcore_new","operation_id":uid(),"expected_branch_id":root,
            "source_kind":"confirmed_menu_archive","expected_source_session_id":sandbox["active_session_id"],
            "source_operation_id":archive["operation_id"],"snapshot":initial,"initial_world":snapshot(other,"b")});
        let prepared = game.ok("prepare", new_run.clone()).await;
        let op = &prepared["operation_id"];
        let iron = &prepared["target_branch_id"];
        let lookup = json!({"operation_id":op});
        assert_ne!(iron, root);
        assert_ne!(prepared["target_session_id"], sandbox["active_session_id"]);
        assert_eq!(game.ready().await["critical_pending"], true);
        game.stop().await;

        let mut game = db.start().await;
        assert_eq!(game.ok("status", lookup.clone()).await, prepared);
        assert_eq!(game.ok("prepare", new_run.clone()).await, prepared);
        let mut forged = new_run.clone();
        forged["initial_world"] = snapshot(house, "c");
        game.reject("prepare", forged).await;
        game.lose_response(&db, "commit", op, "committed").await;

        let mut game = db.start().await;
        let committed = game.ok("status", lookup.clone()).await;
        assert_eq!(committed["target_branch_id"], *iron);
        assert_eq!(committed["target"]["snapshot"], new_run["initial_world"]);
        assert_eq!(game.ok("commit", lookup.clone()).await, committed);
        let pending = game.ready().await;
        assert_eq!(pending["critical_pending"], true);
        assert_eq!(pending["active_mode"], "hardcore");
        game.reject("hardcore_actor_bind", binding(&prepared, "kind-1"))
            .await;
        game.lose_response(&db, "ack", op, "complete").await;

        let mut game = db.start().await;
        let done = game.ok("status", lookup.clone()).await;
        assert_eq!(done["state"], "complete");
        assert_eq!(game.ok("ack", lookup.clone()).await, done);
        assert_eq!(game.ok("commit", lookup).await, done);
        let active = game.ready().await;
        assert_eq!(active["active_session_id"], prepared["target_session_id"]);
        assert_eq!(active["active_branch_id"], *iron);
        assert_eq!(active["critical_pending"], false);
        assert_eq!(active["memory_state"], "ready");
        let current = snapshot(other, "c");
        game.transition(
            json!({"kind":"checkpoint","operation_id":uid(),"expected_branch_id":iron,
            "snapshot":current}),
        )
        .await;
        let catalog = game.ok("catalog", json!({})).await;
        assert_eq!(catalog["branches"].as_array().unwrap().len(), 2);
        let source = current_branch(&catalog, root);
        assert_eq!(source["name"], "Основная ветка");
        assert_eq!(source["session_name"], "Песочница");
        assert_eq!(source["checkpoints"][0]["label"], "Контрольная точка");
        let target = current_branch(&catalog, iron);
        assert_eq!(target["session_name"], "Хардкор");
        for label in ["Начало прохождения", "Контрольная точка"] {
            assert!(
                target["checkpoints"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|cp| cp["label"] == label)
            );
        }
        assert_eq!(
            current_branch(&catalog, iron)["checkpoints"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        game.reject(
            "reconnect",
            json!({"kind":"resume","operation_id":uid(),"expected_branch_id":iron,
            "snapshot":new_run["initial_world"]}),
        )
        .await;
        game.reject(
            "reconnect",
            json!({"kind":"fork","operation_id":uid(),"expected_branch_id":iron,
            "snapshot":current}),
        )
        .await;
        assert_eq!(game.ok("catalog", json!({})).await, catalog);
        let resumed = game
            .ok(
                "reconnect",
                json!({"kind":"resume","operation_id":uid(),"expected_branch_id":iron,
            "snapshot":current}),
            )
            .await;
        assert_eq!(resumed["reconnect"], true);
        game.finish(&resumed).await;
        assert_eq!(game.ok("catalog", json!({})).await, catalog);
        let back=game.transition(json!({"kind":"select_branch","operation_id":uid(),"expected_branch_id":iron,
            "snapshot":current,"target_branch_id":root,"expected_target_session_id":sandbox["active_session_id"]})).await;
        assert_eq!(back["unity_world"], "preserve");
        assert_eq!(back["target"]["snapshot"], initial);
        assert_eq!(game.app.at(), before);
        assert_eq!(game.ready().await, sandbox);
        game.reject("hardcore_actor_bind", binding(&prepared, "kind-1"))
            .await;
        game.stop().await;

        let mut game = db.start().await;
        assert_eq!(game.app.at(), before);
        let later = game
            .transition(
                json!({"kind":"checkpoint","operation_id":uid(),"expected_branch_id":root,
            "snapshot":snapshot(other,"d"),"runtime_events":{"Kind":["late"]}}),
            )
            .await;
        let head = game.app.at();
        let mut end = json!({"operation_id":uid(),"session_id":prepared["target_session_id"],"expected_branch_id":root});
        game.reject("hardcore_end", end.clone()).await;
        end["expected_branch_id"] = iron.clone();
        let receipt = game.ok("hardcore_end", end.clone()).await;
        assert_eq!(receipt["ended_event_id"], end["operation_id"]);
        assert_eq!(receipt["branch_id"], *iron);
        assert_eq!(game.ok("hardcore_end", end.clone()).await, receipt);
        end["operation_id"] = json!(uid());
        game.reject("hardcore_end", end).await;
        for kind in ["select_branch", "resume"] {
            game.reject(
                "prepare",
                json!({"kind":kind,"operation_id":uid(),"expected_branch_id":root,
                "snapshot":later["target"]["snapshot"],"target_branch_id":iron}),
            )
            .await;
        }
        let catalog = game.ok("catalog", json!({})).await;
        assert_eq!(current_branch(&catalog, iron)["game_over"], true);
        assert_eq!(
            current_branch(&catalog, root)["checkpoints"][0]["snapshot"]["scene"],
            other
        );
        assert_eq!(game.app.at(), head);
        assert_eq!(game.ready().await, sandbox);
        let next = game.ironman().await;
        assert_ne!(next["target_branch_id"], *iron);
        assert_ne!(next["target_session_id"], prepared["target_session_id"]);
        game.stop().await;
    }
}

fn turn(binding: &Value, epoch: u64) -> Value {
    let actor = &binding["actor_id"];
    let template = &binding["template_id"];
    json!({"action":"create_task","req_id":uid(),"type":"answer","sender":"Player","character":template,
        "participants":[],"data":{"message":"synthetic turn"},
        "context":{"exact_gameplay_context":"synthetic room",
            "hardcore_actor_memory":{"session_id":binding["session_id"],"branch_id":binding["expected_branch_id"],
                "actor_instance_id":actor,"character_id":template,"epoch":epoch},
            "dialogue":{"speaker_actor_id":"Player","responder_actor_id":actor,
                "participants":[{"actor_id":actor,"character_id":template}]}}})
}

impl Game {
    async fn blocked(&mut self, frame: Value) {
        let before = self.app.at();
        self.send(frame.clone()).await;
        let response = receive_unity(&mut self.read, "task_update", false).await;
        assert_eq!(response["body"]["data"]["req_id"], frame["req_id"]);
        assert_eq!(response["status"], "ABORTED", "{response}");
        assert_eq!(self.app.at(), before);
        assert!(self.calls.try_recv().is_err());
    }
    async fn begin(&mut self, frame: &Value) -> (Value, LlmCall) {
        self.send(frame.clone()).await;
        let pending = receive_unity(&mut self.read, "task_update", false).await;
        assert_eq!(pending["status"], "PENDING", "{pending}");
        let call = tokio::time::timeout(std::time::Duration::from_secs(10), self.calls.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(pending["body"]["data"]["req_id"], frame["req_id"]);
        if frame["context"]["hardcore_actor_memory"].is_object() {
            assert!(
                pending["body"]["data"]
                    .get("unity_retry_message_id")
                    .is_none()
            );
        }
        assert_eq!(
            pending["body"]["data"]["hardcore_actor_memory"],
            frame["context"]["hardcore_actor_memory"]
        );
        (pending["uid"].clone(), call)
    }
    async fn accepted(&mut self, frame: &Value) -> Value {
        let (id, call) = self.begin(frame).await;
        call.reply
            .send(std::sync::Arc::from("synthetic response"))
            .unwrap();
        let reply = receive_unity(&mut self.read, "task_update", true).await;
        assert_eq!(reply["uid"], id);
        assert_eq!(reply["status"], "SUCCESS", "{reply}");
        if frame["context"]["hardcore_actor_memory"].is_object() {
            assert!(
                reply["body"]["data"]
                    .get("unity_retry_message_id")
                    .is_none()
            );
        }
        assert_eq!(
            reply["body"]["data"]["hardcore_actor_memory"],
            frame["context"]["hardcore_actor_memory"]
        );
        reply
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exact_actor_aftermath_reaches_gemini_without_borrowing_sibling_effects() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start().await;
    let run = game.ironman().await;
    let actor = binding(&run, "kind-1");
    game.ok("hardcore_actor_bind", actor.clone()).await;
    let mut frame = turn(&actor, 0);
    let parts = [
        "Комната 🏠",
        "",
        "[Recent Effect Aftermath]OwnMarker[/Recent Effect Aftermath]",
        "[Recent Cognitive Effect Changes]EndedMarker[/Recent Cognitive Effect Changes]",
        "rules",
        "catalog",
        "capabilities",
        "intents",
        "observation",
    ];
    let sizes = parts.map(str::len);
    frame["context"]["exact_gameplay_context"] = json!(parts.concat());
    frame["context"]["exact_section_bytes_v2"] = json!(sizes);
    frame["context"]["exact_section_bytes_v1"] = json!([
        sizes[0],
        sizes[1] + sizes[2],
        sizes[3],
        sizes[4],
        sizes[5],
        sizes[6],
        sizes[7],
        sizes[8]
    ]);
    frame["context"]["cognitive_effect_aftermath"] = json!([{"prompt_text":"SiblingMarker"}]);
    let (id, call) = game.begin(&frame).await;
    let payload = super::local_gemini_payload(call.context).await;
    let system = payload["systemInstruction"].to_string();
    let contents = payload["contents"].to_string();
    let input = contents
        .rfind("synthetic turn")
        .expect("current player input");
    for marker in ["[Recent Effect Aftermath]", "OwnMarker", "EndedMarker"] {
        assert!(
            !system.contains(marker),
            "dynamic effect in static prompt: {marker}"
        );
        assert_eq!(contents.matches(marker).count(), 1, "{marker}");
        assert!(
            contents[..input].contains(marker),
            "effect after input: {marker}"
        );
    }
    assert!(!payload.to_string().contains("SiblingMarker"));
    call.reply
        .send(std::sync::Arc::from("synthetic response"))
        .unwrap();
    let reply = receive_unity(&mut game.read, "task_update", true).await;
    assert_eq!(reply["uid"], id);
    assert_eq!(reply["status"], "SUCCESS");
    game.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn player_gift_retries_only_the_decision_and_keeps_the_next_turn_independent() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start().await;
    let run = game.ironman().await;
    let actor = binding(&run, "kind-1");
    game.ok("hardcore_actor_bind", actor.clone()).await;
    let token = Uuid::new_v4().simple().to_string();
    let mut frame = turn(&actor, 0);
    frame["data"]["player_gift_offer_id"] = json!(token);
    let (id, first) = game.begin(&frame).await;
    let before = first.context.state.clone();
    let mut invalid = neuromita::generation::StructuredResponse::spoken("Already mine");
    invalid.segments[0].hint = Some("Gift received".into());
    invalid.attitude_change = 9.0;
    first.reply.structured(invalid);
    let retry = tokio::time::timeout(std::time::Duration::from_secs(8), game.calls.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        retry
            .context
            .tool_history
            .last()
            .unwrap()
            .text
            .contains(&token)
    );
    let mut decision = neuromita::generation::StructuredResponse::spoken("No thanks");
    decision.segments[0].intents.push(
        serde_json::from_value(json!({
            "type":"inventory.respond_to_mita_offer","payload":{"offer_id":token,"accept":false}
        }))
        .unwrap(),
    );
    retry.reply.structured(decision);
    let reply = receive_unity(&mut game.read, "task_update", true).await;
    assert_eq!(reply["uid"], id);
    assert_eq!(reply["status"], "SUCCESS", "{reply}");
    let result = reply["body"]["result"].to_string();
    assert!(
        result.contains(&token) && result.contains("No thanks"),
        "{result}"
    );
    assert!(!result.contains("Already mine") && !result.contains("Gift received"));
    let (_, next) = game.begin(&turn(&actor, 0)).await;
    assert_eq!(next.context.state.attitude, before.attitude);
    assert_eq!(
        next.context.state.accepted_replies,
        before.accepted_replies + 1
    );
    assert!(
        !next
            .context
            .view
            .messages()
            .iter()
            .any(|entry| entry.content.contains("Already mine"))
    );
    assert!(next.context.tool_history.is_empty());
    next.reply.send("Ordinary answer".into()).unwrap();
    let normal = receive_unity(&mut game.read, "task_update", true).await;
    assert_eq!(normal["status"], "SUCCESS", "{normal}");
    assert!(game.calls.try_recv().is_err());
    game.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_invalid_gift_decisions_fail_without_a_third_call_or_accepted_reply() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start().await;
    let run = game.ironman().await;
    let actor = binding(&run, "kind-1");
    game.ok("hardcore_actor_bind", actor.clone()).await;
    let mut frame = turn(&actor, 0);
    frame["data"]["player_gift_offer_id"] = json!(Uuid::new_v4().simple().to_string());
    let (id, first) = game.begin(&frame).await;
    first.reply.send("Unconfirmed receipt".into()).unwrap();
    let retry = tokio::time::timeout(std::time::Duration::from_secs(8), game.calls.recv())
        .await
        .unwrap()
        .unwrap();
    let mut stale = neuromita::generation::StructuredResponse::spoken("Wrong offer");
    stale.segments[0].intents.push(
        serde_json::from_value(json!({
            "type":"inventory.respond_to_mita_offer",
            "payload":{"offer_id":Uuid::new_v4().simple().to_string(),"accept":true}
        }))
        .unwrap(),
    );
    retry.reply.structured(stale);
    let reply = receive_unity(&mut game.read, "task_update", true).await;
    assert_eq!(reply["uid"], id);
    assert_eq!(reply["status"], "FAILED_ON_GENERATION", "{reply}");
    assert_eq!(
        reply["body"]["result"],
        json!({"hardcore_provider_failure":true,"hardcore_retry_available":true})
    );
    assert_eq!(
        *game.app.game_link().unwrap().observe_unity_retry().borrow(),
        None
    );
    game.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn death_is_atomic_and_foreign_or_expired_actors_never_reach_generation() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start().await;
    let sandbox = game.ready().await;
    let run=game.transition(json!({"operation_id":uid(),"expected_branch_id":sandbox["active_branch_id"],
        "expected_source_session_id":sandbox["active_session_id"],"source_kind":"unopened_sandbox",
        "kind":"hardcore_new","snapshot":snapshot("SceneMenu","a"),"initial_world":snapshot("KindHouse","b")})).await;
    let owner = binding(&run, "kind-1");
    let sibling = binding(&run, "kind-2");
    let foreign = binding(&run, "kind-3");
    let mut neighbour = binding(&run, "cappie-1");
    neighbour["template_id"] = json!("Cappie");
    game.blocked(turn(&owner, 0)).await;
    for actor in [&owner, &sibling, &neighbour] {
        assert_eq!(
            game.ok("hardcore_actor_bind", actor.clone()).await["epoch"],
            0
        );
    }
    let mut conflicting = owner.clone();
    conflicting["template_id"] = neighbour["template_id"].clone();
    game.reject("hardcore_actor_bind", conflicting).await;
    let mut wrong_run = foreign.clone();
    wrong_run["session_id"] = json!(uid());
    game.reject("hardcore_actor_bind", wrong_run).await;
    game.blocked(turn(&foreign, 0)).await;
    let mut wrong = turn(&owner, 0);
    wrong["context"]["dialogue"]["responder_actor_id"] = foreign["actor_id"].clone();
    game.blocked(wrong).await;
    let mut swapped = turn(&owner, 0);
    swapped["context"]["dialogue"]["responder_actor_id"] = sibling["actor_id"].clone();
    game.blocked(swapped).await;
    let mut unscoped = turn(&owner, 0);
    unscoped["context"] = json!({});
    game.blocked(unscoped).await;
    let mut interim = turn(&owner, 0);
    interim["interim_tool_speech"] = json!(true);
    game.blocked(interim).await;
    let original = turn(&owner, 0);
    let response = game.accepted(&original).await;
    let head = game.app.at();
    game.send(original.clone()).await;
    assert_eq!(
        receive_unity(&mut game.read, "task_update", true).await,
        response
    );
    let mut changed = original.clone();
    changed["data"]["message"] = json!("different");
    game.blocked(changed).await;
    let mut death = owner.clone();
    death["operation_id"] = json!(uid());
    db.sql()
        .execute_batch(
            "CREATE TRIGGER fail_death BEFORE INSERT ON timeline_unity_hardcore_actor_deaths
        BEGIN SELECT RAISE(ABORT,'synthetic write fault'); END;",
        )
        .unwrap();
    game.reject("hardcore_actor_death", death.clone()).await;
    assert_eq!(
        game.ok("hardcore_actor_bind", owner.clone()).await["epoch"],
        0
    );
    assert_eq!(game.app.at(), head);
    assert_eq!(game.ready().await["memory_state"], "ready");
    db.sql().execute_batch("DROP TRIGGER fail_death").unwrap();
    let receipt = game.ok("hardcore_actor_death", death.clone()).await;
    assert_eq!(receipt["epoch"], 1);
    assert_eq!(receipt["previous_epoch"], 0);
    assert_eq!(receipt["death_id"], death["operation_id"]);
    assert_eq!(receipt["actor_id"], owner["actor_id"]);
    assert_eq!(game.app.at().through, head.through + 1);
    game.blocked(original.clone()).await;
    game.stop().await;

    let mut game = db.start().await;
    let reconnect = game
        .ok(
            "reconnect",
            json!({"kind":"resume","operation_id":uid(),
        "expected_branch_id":run["target_branch_id"],"snapshot":run["target"]["snapshot"]}),
        )
        .await;
    game.finish(&reconnect).await;
    assert_eq!(
        game.ok("hardcore_actor_death", death.clone()).await,
        receipt
    );
    let mut forged = death.clone();
    forged["actor_id"] = foreign["actor_id"].clone();
    game.reject("hardcore_actor_death", forged.clone()).await;
    forged["operation_id"] = json!(uid());
    // An explicit template permits death before first dialogue, even without a prior bind.
    let mut unbound = forged.clone();
    unbound.as_object_mut().unwrap().remove("template_id");
    game.reject("hardcore_actor_death", unbound).await;
    forged["expected_branch_id"] = json!(uid());
    game.reject("hardcore_actor_death", forged).await;
    game.blocked(turn(&foreign, 0)).await;
    game.blocked(turn(&foreign, 1)).await;
    assert_eq!(game.ok("hardcore_actor_bind", sibling).await["epoch"], 0);
    assert_eq!(game.ok("hardcore_actor_bind", neighbour).await["epoch"], 0);
    assert_eq!(
        game.ok("hardcore_actor_bind", owner.clone()).await["epoch"],
        1
    );
    assert_eq!(game.app.at().through, head.through + 1);
    game.blocked(original).await;
    game.accepted(&turn(&owner, 1)).await;
    let count: i64 = db
        .sql()
        .query_row("SELECT COUNT(*) FROM timeline_resets", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 1);
    db.sql().execute("UPDATE timeline_unity_hardcore_actor_deaths SET receipt_json=json_set(receipt_json,'$.actor_id','kind-2')",[]).unwrap();
    assert_eq!(game.ready().await["memory_state"], "unknown");
    game.reject("hardcore_actor_death", death).await;
    game.blocked(turn(&owner, 1)).await;
    game.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sandbox_fork_confirms_its_own_checkpoint_and_ended_run_stays_locked() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start().await;
    let root = game.ready().await;
    let branch = &root["active_branch_id"];
    let earlier = game
        .transition(
            json!({"operation_id":uid(),"kind":"checkpoint","expected_branch_id":branch,
        "snapshot":snapshot("KindHouse","a")}),
        )
        .await;
    let later = game
        .transition(
            json!({"operation_id":uid(),"kind":"checkpoint","expected_branch_id":branch,
        "snapshot":snapshot("CappieHouse","b")}),
        )
        .await;
    let before = game.app.at();
    game.reject(
        "prepare",
        json!({"kind":"hardcore_new","operation_id":uid(),"expected_branch_id":branch,
        "source_kind":"unopened_sandbox","expected_source_session_id":root["active_session_id"],
        "snapshot":snapshot("SceneMenu","c"),"initial_world":snapshot("KindHouse","d")}),
    )
    .await;
    let mut request = json!({"kind":"resume","operation_id":uid(),"expected_branch_id":branch,
        "checkpoint_id":earlier["target"]["checkpoint_id"],"snapshot":later["target"]["snapshot"]});
    game.reject("prepare", request.clone()).await;
    assert_eq!(game.app.at(), before);
    request["kind"] = json!("fork");
    let child = game.transition(request).await;
    assert_ne!(child["target_branch_id"], *branch);
    assert_eq!(
        child["target"]["checkpoint_id"],
        earlier["target"]["checkpoint_id"]
    );
    game.stop().await;
    let mut game = db.start().await;
    let menu = json!({"operation_id":uid(),"kind":"hardcore_new","expected_branch_id":child["target_branch_id"],
        "source_kind":"confirmed_menu_archive","expected_source_session_id":child["target_session_id"],
        "source_operation_id":child["operation_id"],"snapshot":child["target"]["snapshot"],
        "initial_world":snapshot("CappieHouse","d")});
    let run = game.transition(menu).await;
    let actor = binding(&run, "kind-1");
    game.ok("hardcore_actor_bind", actor.clone()).await;
    let end = json!({"session_id":run["target_session_id"],"expected_branch_id":run["target_branch_id"],"operation_id":uid()});
    let receipt = game.ok("hardcore_end", end.clone()).await;
    game.stop().await;
    let mut game = db.start().await;
    let status = game.ready().await;
    assert_eq!(status["active_game_over"], true);
    assert_eq!(game.ok("hardcore_end", end).await, receipt);
    game.reject("hardcore_actor_bind", actor.clone()).await;
    game.blocked(turn(&actor, 0)).await;
    game.reject(
        "reconnect",
        json!({"operation_id":uid(),"kind":"resume","expected_branch_id":run["target_branch_id"],
        "snapshot":run["target"]["snapshot"]}),
    )
    .await;
    game.transition(json!({"operation_id":uid(),"kind":"select_branch","expected_branch_id":run["target_branch_id"],
        "target_branch_id":branch,"expected_target_session_id":root["active_session_id"],
        "snapshot":run["target"]["snapshot"]})).await;
    assert_eq!(game.ready().await, root);
    game.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reconnect_keeps_private_turns_but_an_unowned_history_cannot_be_rebound() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start().await;
    let run = game.ironman().await;
    let actor = binding(&run, "kind-1");
    game.ok("hardcore_actor_bind", actor.clone()).await;
    game.accepted(&turn(&actor, 0)).await;
    let mut reaction = turn(&actor, 0);
    reaction["type"] = json!("react");
    reaction["data"] =
        json!({"reaction_events":[{"reason":"first"},{"reason":"synthetic private trigger"}]});
    game.accepted(&reaction).await;
    let head = game.app.at();
    let reconnect = || {
        json!({"kind":"resume","operation_id":uid(),"expected_branch_id":run["target_branch_id"],
        "snapshot":run["target"]["snapshot"]})
    };
    game.stop().await;
    let mut game = db.start().await;
    let prepared = game.ok("reconnect", reconnect()).await;
    let mut game = game.redial().await;
    assert_eq!(
        game.ok("status", json!({"operation_id":prepared["operation_id"]}))
            .await,
        prepared
    );
    game.finish(&prepared).await;
    assert_eq!(game.app.at(), head);
    assert_eq!(
        game.ok("hardcore_actor_bind", actor.clone()).await["epoch"],
        0
    );
    db.sql()
        .execute(
            "DELETE FROM timeline_unity_hardcore_actors WHERE actor_id='kind-1'",
            [],
        )
        .unwrap();
    game.reject("hardcore_actor_bind", binding(&run, "kind-2"))
        .await;
    assert_eq!(game.ready().await["memory_state"], "unknown");
    game.reject("reconnect", reconnect()).await;
    assert_eq!(game.app.at(), head);
    game.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reconnect_refuses_unrelated_world_progress_after_latest_hardcore_save() {
    use neuromita::timeline::{
        domain::{BranchId, EventDraft, EventKind, TimelineRepository},
        storage::SqliteTimelineRepository,
    };
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start().await;
    let run = game.ironman().await;
    game.ok("hardcore_actor_bind", binding(&run, "kind-1"))
        .await;
    let at = game.app.at();
    game.stop().await;
    let mut repo = SqliteTimelineRepository::open(db.path()).unwrap();
    let mut world = EventDraft::new(EventKind::UnityEvent);
    world
        .payload
        .insert("text".into(), json!("synthetic private trigger"));
    world.observers.insert(super::CharacterId::Kind);
    repo.append(
        BranchId(at.branch_id),
        at.through,
        "unrelated:world",
        json!({}),
        vec![world],
    )
    .unwrap();
    drop(repo);
    let mut game = db.start().await;
    let before = game.ok("catalog", json!({})).await;
    game.reject(
        "reconnect",
        json!({"kind":"resume","operation_id":uid(),"expected_branch_id":run["target_branch_id"],
        "snapshot":run["target"]["snapshot"]}),
    )
    .await;
    assert_eq!(game.ok("catalog", json!({})).await, before);
    assert_eq!(game.app.at().through, at.through + 1);
    game.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hardcore_rejects_unscoped_service_turns_before_generation() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start().await;
    neuromita::settings::SettingsApi::edit::<neuromita::settings::DialogueSettings>(|s| {
        s.game_master_enabled = true
    })
    .unwrap();
    game.ironman().await;
    for (kind, character) in [
        ("system_info_flush", "Kind"),
        ("game_master_observe", "GameMaster"),
    ] {
        game.blocked(json!({"action":"create_task","req_id":uid(),"type":kind,
            "character":character,"sender":"Player","data":{"message":"Synthetic"}}))
            .await;
    }
    game.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hardcore_player_arrival_can_be_the_first_turn_for_crazy() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start_with_catalog(true).await;
    let sandbox = game.ready().await;
    let run = game
        .transition(json!({
            "operation_id":uid(), "expected_branch_id":sandbox["active_branch_id"],
            "expected_source_session_id":sandbox["active_session_id"],
            "source_kind":"unopened_sandbox", "kind":"hardcore_new",
            "snapshot":snapshot("SceneMenu","a"), "initial_world":snapshot("CrazyHouse","b")
        }))
        .await;
    let mut actor = binding(&run, "crazy-1");
    actor["template_id"] = json!("Crazy");
    game.ok("hardcore_actor_bind", actor.clone()).await;
    let mut frame = turn(&actor, 0);
    frame["type"] = json!("react");
    let reason = "You noticed the player in this house. Address them briefly in character.";
    frame["data"] = json!({
        "message":"player_react", "react_level":"Answer", "reason_type":"RoomEnter",
        "reason_content":reason, "reason":reason, "duration":8.0, "scene":"CrazyHouse",
        "observers":["Crazy"], "event_source":"world.player.entered_house"
    });
    let (id, call) = game.begin(&frame).await;
    let payload = super::local_gemini_payload(call.context).await;
    let contents = payload["contents"].to_string();
    assert_eq!(contents.matches(reason).count(), 1);
    assert!(!contents.contains("player_react"));
    call.reply
        .send(std::sync::Arc::from("synthetic response"))
        .unwrap();
    let reply = receive_unity(&mut game.read, "task_update", true).await;
    assert_eq!(reply["uid"], id);
    assert_eq!(reply["status"], "SUCCESS", "{reply}");
    assert_eq!(
        reply["body"]["data"]["hardcore_actor_memory"],
        frame["context"]["hardcore_actor_memory"]
    );
    game.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bundled_hardcore_dialogue_for_crazy() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start_with_catalog(true).await;
    let sandbox = game.ready().await;
    let before = game
        .app
        .presenter()
        .conversation
        .snapshot(super::CharacterId::Crazy)
        .await
        .unwrap();
    assert!(!before.hardcore && !before.read_only);
    let run=game.transition(json!({"operation_id":uid(),"expected_branch_id":sandbox["active_branch_id"],
        "expected_source_session_id":sandbox["active_session_id"],"source_kind":"unopened_sandbox",
        "kind":"hardcore_new","snapshot":snapshot("SceneMenu","a"),"initial_world":snapshot("CrazyHouse","b")})).await;
    let mut owner = binding(&run, "crazy-1");
    owner["template_id"] = json!("Crazy");
    game.ok("hardcore_actor_bind", owner.clone()).await;
    use neuromita::settings::{SettingsApi, VoiceSettings};
    crate::enable_fixture_tts();
    SettingsApi::edit::<VoiceSettings>(|s| {
        s.in_launcher = true;
        s.in_game = false;
    })
    .unwrap();
    let silent = game.accepted(&turn(&owner, 0)).await;
    assert!(silent["body"]["result"].get("voiceover_path").is_none());
    SettingsApi::edit::<VoiceSettings>(|s| {
        s.in_launcher = false;
        s.in_game = true;
    })
    .unwrap();
    let spoken = game.accepted(&turn(&owner, 0)).await;
    let first = spoken["body"]["result"]["voiceover_path"].as_str().unwrap();
    assert!(std::fs::read(first).unwrap().starts_with(b"RIFF"));
    let after = game
        .app
        .presenter()
        .conversation
        .snapshot(super::CharacterId::Crazy)
        .await
        .unwrap();
    assert!(after.hardcore && after.read_only);
    let mut second = binding(&run, "crazy-2");
    second["template_id"] = json!("Crazy");
    game.ok("hardcore_actor_bind", second.clone()).await;
    let other = game.accepted(&turn(&second, 0)).await;
    let second_path = other["body"]["result"]["voiceover_path"].as_str().unwrap();
    assert_ne!(first, second_path);
    assert!(std::fs::read(second_path).unwrap().starts_with(b"RIFF"));
    std::fs::remove_file(first).unwrap();
    std::fs::remove_file(second_path).unwrap();
    game.app.shutdown().await.unwrap();
}
