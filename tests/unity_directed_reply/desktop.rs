use super::{LlmCall, TEST_LOCK, config};
use neuromita::{
    app::{ApplicationConfig, ApplicationLifecycle},
    character::CharacterId,
    game_link::GameLinkConfig,
    request::TurnIntent,
};
use serde_json::{Value, json};
use std::{net::SocketAddr, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    net::{
        TcpStream,
        tcp::{OwnedReadHalf, OwnedWriteHalf},
    },
    sync::mpsc,
    time::timeout,
};
use uuid::Uuid;

const WAIT: Duration = Duration::from_secs(10);

fn setup() -> (ApplicationConfig, mpsc::UnboundedReceiver<LlmCall>) {
    let (sent, calls) = mpsc::unbounded_channel();
    let mut configuration = config(sent);
    let mut link = GameLinkConfig::new("127.0.0.1:0".parse().unwrap());
    link.max_sessions = 1;
    configuration.game_link = Some(link);
    (configuration, calls)
}

struct Client {
    read: Lines<BufReader<OwnedReadHalf>>,
    write: OwnedWriteHalf,
    route: Value,
}

impl Client {
    async fn connect(addr: SocketAddr) -> Self {
        let (read, write) = TcpStream::connect(addr).await.unwrap().into_split();
        Self {
            read: BufReader::new(read).lines(),
            write,
            route: json!({}),
        }
    }
    async fn send(&mut self, mut frame: Value) {
        for (key, value) in self.route.as_object().unwrap() {
            if frame.get(key).is_none() {
                frame[key] = value.clone();
            }
        }
        self.write
            .write_all(format!("{frame}\n").as_bytes())
            .await
            .unwrap();
    }
    async fn next(&mut self) -> Value {
        let line = timeout(WAIT, self.read.next_line())
            .await
            .unwrap()
            .unwrap()
            .expect("unexpected EOF");
        let frame: Value = serde_json::from_str(&line).unwrap();
        for (key, value) in self.route.as_object().unwrap() {
            assert_eq!(frame[key], *value, "{frame}");
        }
        frame
    }
    async fn response(&mut self) -> Value {
        loop {
            let frame = self.next().await;
            if self.route["client_role"] == "desktop" || frame["type"] != "loaded_settings" {
                return frame;
            }
        }
    }

    async fn desktop(addr: SocketAddr, character: &str) -> Self {
        let mut client = Self::connect(addr).await;
        client
            .send(json!({"action":"hello","client_role":"desktop","character":character}))
            .await;
        let hello = client.next().await;
        assert_eq!(hello["type"], "hello_ack", "{hello}");
        assert_eq!(hello["owns_player_input"], false);
        assert_eq!(hello["character"], character);
        assert_eq!(hello["client_role"], "desktop");
        assert!(!hello["session_id"].as_str().unwrap().is_empty());
        client.route =
            json!({"session_id":hello["session_id"],"client_role":"desktop","character":character});
        client
    }
    async fn game(addr: SocketAddr) -> Self {
        let mut client = Self::connect(addr).await;
        client
            .send(json!({"action":"hello","client_role":"game"}))
            .await;
        assert_eq!(client.next().await["owns_player_input"], true);
        assert_eq!(client.next().await["type"], "loaded_settings");
        client
    }
    async fn update(&mut self, req: &str, status: &str) -> Value {
        let frame = self.response().await;
        assert_eq!(frame["type"], "task_update", "{frame}");
        assert_eq!(frame["status"], status, "{frame}");
        assert_eq!(frame["body"]["status"], status);
        assert_eq!(frame["uid"], frame["body"]["uid"]);
        assert_eq!(frame["body"]["data"]["req_id"], req);
        frame
    }
    async fn reject(&mut self, frame: Value) {
        self.send(frame.clone()).await;
        let error = self.next().await;
        assert_eq!(error["type"], "error", "{frame} -> {error}");
        assert!(!error["error"].as_str().unwrap().is_empty());
        if let Some(req) = frame.get("req_id") {
            assert_eq!(error["req_id"], *req);
        }
    }
}

fn answer(character: &str, req: &str, text: &str) -> Value {
    json!({"action":"create_task","type":"answer","character":character,"req_id":req,"sender":"Player",
        "participants":["Player",character],"data":{"message":text},
        "context":{"desktop_mode":true,"desktop_proactive":text.is_empty()}})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn parallel_game_and_desktop_route_history_answers_and_initiative() {
    let _lock = TEST_LOCK.lock().await;
    let (mut cfg, mut calls) = setup();
    // The desktop provider deliberately waits for two game requests and the
    // overlapping desktop rejection. Keep each individual socket deadline.
    cfg.presets = neuromita::generation::PresetCatalog::single(super::preset(WAIT * 4));
    let app = ApplicationLifecycle::start(cfg).await.unwrap();
    let link = app.game_link().unwrap();
    let addr = link.address();
    let mut overlay = Client::desktop(addr, "Mila").await;
    assert_eq!(link.connected_sessions(), 0);
    let mut game = Client::game(addr).await;
    assert_eq!(link.connected_sessions(), 1);
    overlay.send(json!({"action":"desktop_state","desktop_state":{"appearance":"full_body","activity":"sitting","watching_screen":true}})).await;
    let ack = overlay.next().await;
    assert_eq!(ack["type"], "desktop_state_ack");
    assert_eq!(ack["watching"], false);
    overlay.send(answer("Mila", "r1", "private")).await;
    let first = overlay.update("r1", "PENDING").await;
    let mila = timeout(WAIT, calls.recv()).await.unwrap().unwrap();
    assert_eq!(mila.context.character_id, CharacterId::Mila);
    let runtime = mila.context.runtime_context.as_ref().unwrap();
    assert_eq!(runtime.world["desktop_state"]["activity"], "sitting");
    assert_eq!(runtime.world["desktop_state"]["watching_screen"], false);
    overlay.reject(answer("Mila", "r2", "overlap")).await;
    let id = Uuid::new_v4().simple().to_string();
    let mut task = answer("Mila", &id, "game");
    task["context"] = json!({});
    game.send(task.clone()).await;
    game.update(&id, "ABORTED").await;
    task["character"] = json!("Kind");
    task["participants"] = json!(["Player", "Kind"]);
    game.send(task).await;
    let kind = timeout(WAIT, calls.recv()).await.unwrap().unwrap();
    assert_eq!(kind.context.character_id, CharacterId::Kind);
    assert_eq!(kind.context.view.count(), 1);
    assert!(
        kind.context
            .runtime_context
            .as_ref()
            .unwrap()
            .world
            .get("desktop_state")
            .is_none()
    );
    kind.reply.send("in game".into()).unwrap();
    let result = loop {
        let frame = game.response().await;
        assert_eq!(frame["body"]["data"]["req_id"], id);
        if frame["status"] != "PENDING" {
            break frame;
        }
    };
    assert_eq!(result["body"]["result"]["response"], "in game");
    drop(game);
    mila.reply.send("on desktop".into()).unwrap();
    let done = overlay.update("r1", "SUCCESS").await;
    assert_eq!(first["uid"], done["uid"]);
    assert_eq!(done["body"]["result"]["response"], "on desktop");
    assert_eq!(done["body"]["result"]["segments"][0]["text"], "on desktop");
    overlay.reject(answer("Mila", "r1", "duplicate")).await;
    let at = app.at();
    overlay.send(answer("Mila", "r3", "")).await;
    overlay.update("r3", "PENDING").await;
    let proactive = timeout(WAIT, calls.recv()).await.unwrap().unwrap();
    assert_eq!(proactive.context.focus.intent, TurnIntent::Initiate);
    assert_eq!(proactive.context.view.count(), 2);
    assert_eq!(app.at(), at);
    proactive.reply.send("initiative".into()).unwrap();
    overlay.update("r3", "SUCCESS").await;
    assert_eq!(app.at().through, at.through + 1);
    app.shutdown().await.unwrap();
}

#[tokio::test]
async fn roles_are_immutable_and_manual_capture_does_not_cross_sockets() {
    let _lock = TEST_LOCK.lock().await;
    let (cfg, mut calls) = setup();
    let app = ApplicationLifecycle::start(cfg).await.unwrap();
    let addr = app.game_link().unwrap().address();
    let mut game = Client::game(addr).await;
    let at = app.at();
    let mut desktop = Client::desktop(addr, "ShortHair").await;
    for name in ["Kind", "Crazy", "Cappie", "Mila", "Sleepy"] {
        let mut other = Client::desktop(addr, name).await;
        other
            .send(json!({"action":"desktop_state","desktop_state":{"watching_screen":false}}))
            .await;
        assert_eq!(other.next().await["watching"], false);
    }
    for name in ["ShortHair", "TwoD", "Ghost", "GameMaster", "kind", "1", ""] {
        let mut denied = Client::connect(addr).await;
        denied
            .reject(json!({"action":"hello","character":name,"client_role":"desktop"}))
            .await;
    }
    for frame in [
        json!({"action":"hello","client_role":"game"}),
        json!({"action":"timeline","protocol_version":1,"command":"catalog","req_id":"read"}),
        json!({"action":"get_settings"}),
        json!({"action":"action_receipt","data":{}}),
        json!({"action":"speech_state","active":true,"client_role":"game"}),
        json!({"action":"asr_ptt_state","session_id":"bad","generation":1,"active":true,"cancelled":false}),
        json!({"action":"desktop_state","desktop_state":{"watching_screen":"true"}}),
        answer("Kind", "other", "wrong"),
    ] {
        desktop.reject(frame).await;
    }
    for (field, value) in [
        ("type", json!("react")),
        ("sender", json!("Kind")),
        ("participants", json!(["Player", "ShortHair", "Kind"])),
        ("character_id", json!("Kind")),
        ("session_id", json!("wrong")),
        ("client_role", json!("game")),
        ("data", json!({"message":"x","character":"Kind"})),
        (
            "context",
            json!({"desktop_mode":true,"desktop_proactive":false,"hardcore_actor_memory":{}}),
        ),
        (
            "context",
            json!({"desktop_mode":true,"desktop_proactive":true}),
        ),
        ("game_state", json!({})),
    ] {
        let mut frame = answer("ShortHair", "bad", "text");
        frame[field] = value;
        desktop.reject(frame).await;
    }
    desktop
        .send(json!({"action":"asr_ptt_state","active":true,"cancelled":false,"generation":1}))
        .await;
    let capture = desktop.next().await;
    assert_eq!(capture["type"], "asr_capture_state");
    assert_eq!(capture["active"], false);
    assert!(capture["error"].is_string());
    game.send(json!({"action":"get_settings"})).await;
    assert_eq!(game.next().await["type"], "loaded_settings");
    assert_eq!(app.at(), at);
    assert!(calls.try_recv().is_err());
    app.shutdown().await.unwrap();
}

#[tokio::test]
async fn stale_turn_cannot_follow_a_selection_change_or_reconnect() {
    let _lock = TEST_LOCK.lock().await;
    let (cfg, mut calls) = setup();
    let app = ApplicationLifecycle::start(cfg).await.unwrap();
    let addr = app.game_link().unwrap().address();
    let mut client = Client::desktop(addr, "Crazy").await;
    client.send(answer("Crazy", "r1", "old")).await;
    client.update("r1", "PENDING").await;
    let old = timeout(WAIT, calls.recv()).await.unwrap().unwrap();
    let selection = app.timeline_selection();
    app.select_timeline_branch(selection.branch_id, selection)
        .unwrap();
    assert!(
        timeout(WAIT, client.read.next_line())
            .await
            .unwrap()
            .unwrap()
            .is_none()
    );
    timeout(WAIT, async {
        let mut reply = old.reply;
        reply.closed().await;
    })
    .await
    .unwrap();
    let mut next = Client::desktop(addr, "Crazy").await;
    assert_ne!(client.route["session_id"], next.route["session_id"]);
    let mut stale = answer("Crazy", "r1", "stale");
    stale["session_id"] = client.route["session_id"].clone();
    next.reject(stale).await;
    next.send(answer("Crazy", "r1", "new")).await;
    let submitted = next.update("r1", "PENDING").await;
    let reply = timeout(WAIT, calls.recv()).await.unwrap().unwrap();
    drop(reply.reply);
    let failed = next.update("r1", "FAILED_ON_GENERATION").await;
    assert_eq!(submitted["uid"], failed["uid"]);
    app.shutdown().await.unwrap();
}

#[cfg(feature = "sqlite-system")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn desktop_cannot_cross_pending_or_committed_hardcore_boundary() {
    use neuromita::timeline::{
        TimelineConfig,
        domain::{BranchId, SessionId},
    };
    let _lock = TEST_LOCK.lock().await;
    let (mut cfg, mut calls) = setup();
    let path = std::env::temp_dir().join(format!("desktop-hardcore-{}.db", Uuid::new_v4()));
    let root = BranchId::new();
    cfg.timeline = TimelineConfig::Sqlite {
        database: path.clone(),
        session: SessionId::new(),
        root,
    };
    let app = ApplicationLifecycle::start(cfg).await.unwrap();
    let addr = app.game_link().unwrap().address();
    let mut game = Client::game(addr).await;
    let mut desktop = Client::desktop(addr, "Cappie").await;
    let snapshot = |sha: &str| json!({"version":1,"snapshot_id":Uuid::new_v4(),"sha256":sha.repeat(64),"scene":"KindHouse"});
    let operation = Uuid::new_v4();
    let prepare = json!({"action":"timeline","protocol_version":1,"command":"prepare","req_id":"prepare",
        "operation_id":operation,"kind":"hardcore_new","expected_branch_id":root.0,
        "snapshot":snapshot("a"),"initial_world":snapshot("b")});
    desktop.reject(prepare.clone()).await;
    game.send(prepare).await;
    let prepared = game.response().await;
    assert_eq!(prepared["ok"], true, "{prepared}");
    assert!(
        timeout(WAIT, desktop.read.next_line())
            .await
            .unwrap()
            .unwrap()
            .is_none()
    );
    let mut desktop = Client::desktop(addr, "Cappie").await;
    desktop.reject(answer("Cappie", "pending", "")).await;
    for command in ["commit", "ack"] {
        game.send(json!({"action":"timeline","protocol_version":1,"command":command,"req_id":command,"operation_id":operation})).await;
        let result = game.response().await;
        assert_eq!(result["ok"], true, "{result}");
    }
    assert!(
        timeout(WAIT, desktop.read.next_line())
            .await
            .unwrap()
            .unwrap()
            .is_none()
    );
    let mut desktop = Client::desktop(addr, "Cappie").await;
    let at = app.at();
    let selected = app.timeline_selection();
    assert_ne!(selected.branch_id, root);
    desktop.reject(answer("Cappie", "reply", "forbidden")).await;
    desktop.reject(answer("Cappie", "initiate", "")).await;
    let mut forged = answer("Cappie", "forged", "forbidden");
    forged["context"]["hardcore_actor_memory"] =
        json!({"character_id":"Cappie","actor_instance_id":"forged"});
    desktop.reject(forged).await;
    desktop.reject(json!({"action":"timeline","command":"hardcore_reset","req_id":"reset","protocol_version":1})).await;
    assert_eq!(app.timeline_selection(), selected);
    assert_eq!(app.at(), at);
    assert!(calls.try_recv().is_err());
    app.shutdown().await.unwrap();
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn desktop_audio_remains_readable_after_disconnect_for_slow_clients() {
    use neuromita::{
        audio::segment::SpeechSegment,
        settings::{SettingsApi, VoiceSettings},
        voice::{AudioArtifact, AudioFormat, VoiceFuture, VoiceOptions, VoiceProvider},
    };
    use std::{path::Path, sync::Arc};

    struct Speech(Arc<[u8]>);
    impl VoiceProvider for Speech {
        fn synthesize(&self, text: Arc<str>, options: VoiceOptions) -> VoiceFuture<'_> {
            assert_eq!(text.as_ref(), "slow reader");
            assert_eq!(options.character, Some(CharacterId::Kind));
            Box::pin(async {
                Ok(AudioArtifact {
                    format: AudioFormat::Wave,
                    bytes: self.0.clone(),
                })
            })
        }
    }

    let _lock = TEST_LOCK.lock().await;
    let (mut cfg, mut calls) = setup();
    let expected: Arc<[u8]> = SpeechSegment {
        samples: vec![12i16; 320],
    }
    .as_wav()
    .unwrap()
    .into();
    cfg.voice = Arc::new(Speech(expected.clone()));
    let app = ApplicationLifecycle::start(cfg).await.unwrap();
    crate::enable_fixture_tts();
    SettingsApi::edit::<VoiceSettings>(|settings| settings.in_game = true).unwrap();
    let mut overlay = Client::desktop(app.game_link().unwrap().address(), "Kind").await;
    overlay.send(answer("Kind", "audio", "hello")).await;
    let pending = overlay.update("audio", "PENDING").await;
    let generated = timeout(WAIT, calls.recv()).await.unwrap().unwrap();
    generated.reply.send("slow reader".into()).unwrap();
    let audio = loop {
        let frame = overlay.next().await;
        assert_eq!(frame["uid"], pending["uid"]);
        if frame["status"] == "VOICING" {
            continue;
        }
        assert_eq!(frame["status"], "SUCCESS", "{frame}");
        break frame["body"]["result"]["voiceover_path"]
            .as_str()
            .unwrap()
            .to_owned();
    };
    drop(overlay);
    app.shutdown().await.unwrap();
    let id = Uuid::parse_str(Path::new(&audio).file_stem().unwrap().to_str().unwrap()).unwrap();
    let path = std::env::temp_dir()
        .join("neuromita-unity-voice")
        .join(format!("{id}.wav"));
    assert_eq!(Path::new(&audio), path);
    assert_eq!(std::fs::read(&path).unwrap(), expected.as_ref());
    std::fs::remove_file(path).unwrap();
}

#[tokio::test]
async fn voice_failure_preserves_text_and_desktop_permission_can_be_revoked() {
    use neuromita::settings::{GameLinkSettings, SettingsApi, VoiceSettings};
    let _lock = TEST_LOCK.lock().await;
    let (cfg, mut calls) = setup();
    let app = ApplicationLifecycle::start(cfg).await.unwrap();
    let addr = app.game_link().unwrap().address();
    crate::enable_fixture_tts();
    SettingsApi::edit::<VoiceSettings>(|settings| settings.in_game = true).unwrap();
    let mut overlay = Client::desktop(addr, "Kind").await;
    overlay.send(answer("Kind", "voice", "hello")).await;
    let pending = overlay.update("voice", "PENDING").await;
    let generated = timeout(WAIT, calls.recv()).await.unwrap().unwrap();
    generated.reply.send("retained text".into()).unwrap();
    loop {
        let frame = overlay.next().await;
        assert_eq!(frame["uid"], pending["uid"]);
        if frame["status"] == "VOICING" {
            continue;
        }
        assert_eq!(frame["status"], "FAILED_ON_VOICEOVER", "{frame}");
        assert_eq!(frame["body"]["result"]["response"], "retained text");
        assert!(frame["body"]["result"].get("voiceover_path").is_none());
        break;
    }
    SettingsApi::edit::<GameLinkSettings>(|settings| settings.ignore_requests = true).unwrap();
    let at = app.at();
    overlay.reject(answer("Kind", "new", "no")).await;
    assert_eq!(at, app.at());
    SettingsApi::edit::<GameLinkSettings>(|settings| settings.desktop_allowed = false).unwrap();
    assert!(
        timeout(WAIT, overlay.read.next_line())
            .await
            .unwrap()
            .unwrap()
            .is_none()
    );
    let mut blocked = Client::connect(addr).await;
    blocked
        .reject(json!({"action":"hello","client_role":"desktop","character":"Kind"}))
        .await;
    let _game = Client::game(addr).await;
    app.shutdown().await.unwrap();
}
