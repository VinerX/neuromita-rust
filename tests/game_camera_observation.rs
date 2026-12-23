use std::{net::SocketAddr, num::NonZeroUsize, path::PathBuf, sync::Arc, time::Duration};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use neuromita::{
    app::{ApplicationConfig, ApplicationLifecycle, RuntimeLimits},
    character::CharacterId,
    game_link::GameLinkConfig,
    generation::{
        GenerationError, GenerationInput, GenerationPreset, GenerationProvider, ProviderFuture,
        ProviderKind, ProviderTemplate, ResponseGenerator, StructuredResponse,
        gemini::{GeminiTemplate, GenerationSettings},
        multimodal::gemini_contents,
    },
    settings::{CaptureSettings, SettingsApi},
    timeline::{
        EventId,
        domain::{EventKind, TimelineMessagePart, parse_message_content},
        storage::assets::TimelineAssetStore,
    },
};
use ring::digest::{SHA256, digest};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{
        TcpStream,
        tcp::{OwnedReadHalf, OwnedWriteHalf},
    },
    sync::mpsc,
    time::timeout,
};
use uuid::Uuid;

struct Provider(mpsc::UnboundedSender<GenerationInput>);
impl GenerationProvider for Provider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Gemini
    }
    fn generate(&self, input: GenerationInput, _: ProviderTemplate) -> ProviderFuture<'_> {
        Box::pin(async move {
            self.0
                .send(input)
                .map_err(|_| GenerationError::Transport("fixture stopped".into()))?;
            Ok(StructuredResponse::spoken("I can see the game world."))
        })
    }
}
struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Client {
    reader: BufReader<OwnedReadHalf>,
    writer: OwnedWriteHalf,
}
impl Client {
    async fn connect(address: SocketAddr) -> Self {
        let (reader, writer) = TcpStream::connect(address).await.unwrap().into_split();
        Self {
            reader: BufReader::new(reader),
            writer,
        }
    }
    async fn command(&mut self, mut value: Value) -> Value {
        if value.get("command_id").is_none() {
            value["command_id"] = json!(Uuid::new_v4());
        }
        let id = value["command_id"].clone();
        self.writer
            .write_all(format!("{value}\n").as_bytes())
            .await
            .unwrap();
        timeout(Duration::from_secs(10), async {
            loop {
                let mut line = String::new();
                assert!(self.reader.read_line(&mut line).await.unwrap() > 0);
                let result: Value = serde_json::from_str(&line).unwrap();
                if result["command_id"] == id {
                    return result;
                }
            }
        })
        .await
        .unwrap()
    }
    async fn begin(&mut self, descriptor: Value) -> Value {
        self.command(json!({"command":"begin_camera_observation","descriptor":descriptor}))
            .await
    }
    async fn chunk(&mut self, upload: &Value, frame: usize, offset: usize, bytes: &[u8]) -> Value {
        self.command(json!({"command":"camera_observation_chunk","upload_id":upload,"frame_index":frame,"offset":offset,"data_base64":STANDARD.encode(bytes)})).await
    }
    async fn fill(&mut self, upload: &Value, frame: usize, from: usize, bytes: &[u8]) {
        for (index, chunk) in bytes[from..].chunks(32 * 1024).enumerate() {
            let offset = from + index * 32 * 1024;
            let response = self.chunk(upload, frame, offset, chunk).await;
            assert_eq!(response["type"], "camera_chunk_accepted", "{response}");
            assert_eq!(response["next_offset"], offset + chunk.len());
        }
    }
    async fn abort(&mut self, upload: &Value) {
        assert_eq!(
            self.command(json!({"command":"abort_camera_observation","upload_id":upload}))
                .await["type"],
            "camera_observation_aborted"
        );
    }
}
fn descriptor(event: Uuid, revision: u64, bytes: &[u8], count: usize) -> Value {
    let sha256 = digest(&SHA256, bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    json!({"event_id":event,"character":"Crazy","mode":"on_demand","occurred_at_unix_ms":100,"settings_revision":revision,"frames":(0..count).map(|i|json!({"captured_at_unix_ms":90+i,"size_bytes":bytes.len(),"sha256":sha256})).collect::<Vec<_>>()})
}
fn revision() -> u64 {
    SettingsApi::snapshot::<CaptureSettings>().unwrap().revision
}
fn enable(on: bool) {
    SettingsApi::edit::<CaptureSettings>(|settings| settings.game_camera.enabled = on).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn game_camera_transfers_private_verified_observations_and_reacts_only_explicitly() {
    let temp = Temp(std::env::temp_dir().join(format!("game-camera-{}", Uuid::new_v4())));
    std::fs::create_dir_all(&temp.0).unwrap();
    let assets = Arc::new(TimelineAssetStore::new(temp.0.join("assets"), 2 * 1024 * 1024).unwrap());
    let (sent, mut calls) = mpsc::unbounded_channel();
    let preset = GenerationPreset::new(ProviderTemplate::Gemini(
        GeminiTemplate::google(
            "test-model",
            "fixture-key",
            GenerationSettings::new(0.0, 128, Duration::from_secs(5)).unwrap(),
        )
        .unwrap(),
    ));
    let mut config = ApplicationConfig::minimal(
        preset,
        ResponseGenerator::new([Arc::new(Provider(sent)) as Arc<dyn GenerationProvider>]).unwrap(),
        RuntimeLimits {
            request_queue: NonZeroUsize::new(4).unwrap(),
            discovery_buffer: NonZeroUsize::new(8).unwrap(),
            character_commands: NonZeroUsize::new(8).unwrap(),
            presenter_updates: NonZeroUsize::new(8).unwrap(),
            retained_finished: NonZeroUsize::new(8).unwrap(),
        },
        "127.0.0.1:0".parse().unwrap(),
    );
    config.game_link = Some(GameLinkConfig::new("127.0.0.1:0".parse().unwrap()));
    config.timeline_assets = Some(assets.clone());
    let app = ApplicationLifecycle::start(config).await.unwrap();
    let address = app.game_link().unwrap().address();
    let jpeg = include_bytes!("../assets/launcher_ui/bg.jpg").as_slice();
    let file = temp.0.join("same-image.jpg");
    std::fs::write(&file, jpeg).unwrap();
    let mut a = Client::connect(address).await;
    let hello = a.command(json!({"command":"hello"})).await;
    assert_eq!(hello["type"], "hello_ack");
    let mut b = Client::connect(address).await;
    assert_eq!(
        b.command(json!({"command":"hello"})).await["type"],
        "hello_ack"
    );
    let event = Uuid::new_v4();
    assert_eq!(
        a.begin(descriptor(event, revision(), jpeg, 1)).await["code"],
        "camera_rejected"
    );
    enable(true);
    let settings = a.command(json!({"command":"get_game_settings"})).await;
    assert_eq!(settings["game_camera"]["enabled"], true);
    assert_eq!(settings["revision"], revision());
    let invalid_jpeg = [255, 216, 1, 2, 255, 217];
    let mut mixed = descriptor(Uuid::new_v4(), revision(), jpeg, 1);
    mixed["frames"]
        .as_array_mut()
        .unwrap()
        .push(descriptor(Uuid::new_v4(), revision(), &invalid_jpeg, 2)["frames"][1].clone());
    let inventory_before = assets.inventory(&[]).unwrap();
    assert!(inventory_before.orphan_candidates.is_empty());
    let upload = a.begin(mixed).await["upload_id"].clone();
    a.fill(&upload, 0, 0, jpeg).await;
    a.fill(&upload, 1, 0, &invalid_jpeg).await;
    assert_eq!(
        a.command(json!({"command":"commit_camera_observation","upload_id":upload}))
            .await["code"],
        "camera_rejected"
    );
    assert_eq!(assets.inventory(&[]).unwrap(), inventory_before);
    assert_eq!(app.at().through, 0);
    let file_part =
        neuromita::timeline::file_attachments::import_local_file(&assets, &file).unwrap();
    let desc = descriptor(event, revision(), jpeg, 2);
    let mut bad = desc.clone();
    bad["mode"] = json!("continuous");
    assert_eq!(a.begin(bad).await["code"], "camera_rejected");
    assert_eq!(
        a.begin(descriptor(event, revision(), jpeg, 5)).await["code"],
        "camera_rejected"
    );
    let mut oversized = desc.clone();
    oversized["frames"][0]["size_bytes"] = json!(2 * 1024 * 1024 + 1);
    assert_eq!(a.begin(oversized).await["code"], "camera_rejected");
    let ready = a.begin(desc.clone()).await;
    assert_eq!(ready["type"], "camera_observation_ready", "{ready}");
    let upload = ready["upload_id"].clone();
    assert_eq!(a.begin(desc.clone()).await["upload_id"], upload);
    assert_eq!(
        b.chunk(&upload, 0, 0, &jpeg[..64]).await["code"],
        "camera_chunk_rejected"
    );
    assert_eq!(
        b.command(json!({"command":"commit_camera_observation","upload_id":upload}))
            .await["code"],
        "camera_rejected"
    );
    assert_eq!(
        a.chunk(&upload, 0, 1, &jpeg[..64]).await["code"],
        "camera_chunk_rejected"
    );
    assert_eq!(
        a.chunk(&upload, 0, 0, &jpeg[..32769]).await["code"],
        "camera_chunk_rejected"
    );
    assert_eq!(a.chunk(&upload, 0, 0, &jpeg[..64]).await["next_offset"], 64);
    assert_eq!(a.chunk(&upload, 0, 0, &jpeg[..64]).await["next_offset"], 64);
    assert_eq!(
        a.chunk(&upload, 0, 0, &[0; 64]).await["code"],
        "camera_chunk_rejected"
    );
    let commit = json!({"command_id":Uuid::new_v4(),"command":"commit_camera_observation","upload_id":upload});
    assert_eq!(a.command(commit.clone()).await["code"], "camera_rejected");
    assert_eq!(app.at().through, 0);
    a.fill(&upload, 0, 64, jpeg).await;
    a.fill(&upload, 1, 0, jpeg).await;
    let published = a.command(commit.clone()).await;
    assert_eq!(
        published["type"], "camera_observation_published",
        "{published}"
    );
    assert_eq!(published["event_id"], json!(event));
    assert_eq!(published["replayed"], false);
    assert_eq!(a.command(commit.clone()).await["replayed"], true);
    assert_eq!(app.at().through, 1);
    let snapshot = app
        .presenter()
        .conversation
        .snapshot(CharacterId::Crazy)
        .await
        .unwrap();
    let message = snapshot
        .messages
        .iter()
        .find(|m| m.event_id == EventId(event))
        .unwrap();
    assert_eq!(message.kind, EventKind::CharacterObservation);
    assert_eq!(message.speaker.as_deref(), Some("World"));
    assert_eq!(message.fields["provenance"]["source"], "mita_camera");
    assert_eq!(message.fields["provenance"]["perspective"], "character");
    assert_eq!(message.fields["provenance"]["trigger"], "on_demand");
    assert_eq!(message.fields["provenance"]["representation"], "sequence");
    assert_eq!(
        message.fields["provenance"]["game_session"],
        hello["session_id"]
    );
    assert_eq!(
        message.fields["provenance"]["captured_at_unix_ms"],
        json!([90, 91])
    );
    let parts = parse_message_content(&message.fields["content"]).unwrap();
    assert_eq!(parts.len(), 3);
    assert!(
        matches!((&parts[1],&parts[2]),(TimelineMessagePart::Image{asset:a},TimelineMessagePart::Image{asset:b}) if a==b)
    );
    assert_eq!(
        parts[1].asset(),
        file_part.asset(),
        "manual file and game frame must share canonical asset identity"
    );
    let other = app
        .presenter()
        .conversation
        .snapshot(CharacterId::Kind)
        .await
        .unwrap();
    assert!(other.messages.iter().all(|m| m.event_id != EventId(event)));
    assert!(
        timeout(Duration::from_millis(50), calls.recv())
            .await
            .is_err()
    );
    let retry = a.begin(desc.clone()).await["upload_id"].clone();
    a.fill(&retry, 0, 0, jpeg).await;
    a.fill(&retry, 1, 0, jpeg).await;
    assert_eq!(
        a.command(json!({"command":"commit_camera_observation","upload_id":retry}))
            .await["replayed"],
        true
    );
    assert_eq!(app.at().through, 1);
    assert_eq!(
        b.command(json!({"command":"react","character":"Kind","event_id":event}))
            .await["code"],
        "request_rejected"
    );
    SettingsApi::edit::<neuromita::settings::GameLinkSettings>(|v| v.ignore_requests = true)
        .unwrap();
    let blocked_settings = a.command(json!({"command":"get_game_settings"})).await;
    assert_eq!(blocked_settings["requests"]["ignore_requests"], true);
    for request in [
        json!({"command":"react","character":"Crazy","event_id":event}),
        json!({"command":"initiate","character":"Crazy"}),
        json!({"command":"reply","character":"Crazy","message_id":event}),
    ] {
        let rejected = a.command(request).await;
        assert_eq!(rejected["code"], "request_rejected", "{rejected}");
        assert_eq!(
            rejected["error"],
            "generation requests from the game are disabled"
        );
    }
    assert_eq!(a.command(json!({"command":"ping"})).await["type"], "pong");
    assert_eq!(app.at().through, 1);
    assert!(
        timeout(Duration::from_millis(50), calls.recv())
            .await
            .is_err()
    );
    SettingsApi::edit::<neuromita::settings::GameLinkSettings>(|v| v.ignore_requests = false)
        .unwrap();
    let accepted = a
        .command(json!({"command":"react","character":"Crazy","event_id":event}))
        .await;
    assert_eq!(accepted["type"], "request_accepted", "{accepted}");
    let input = timeout(Duration::from_secs(5), calls.recv())
        .await
        .unwrap()
        .unwrap();
    let contents = gemini_contents(&input.context.view, input.assets.as_ref().unwrap()).unwrap();
    assert_eq!(contents[0]["role"], "user");
    assert!(
        contents[0]["parts"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Your eyes")
    );
    for i in [1, 2] {
        assert_eq!(
            STANDARD
                .decode(
                    contents[0]["parts"][i]["inlineData"]["data"]
                        .as_str()
                        .unwrap()
                )
                .unwrap(),
            jpeg
        );
    }
    let mut head = app.at().through;
    for _ in 0..100 {
        if app.active_requests() == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(app.active_requests(), 0);
    head = app.at().through.max(head);
    let mut corrupt = descriptor(Uuid::new_v4(), revision(), jpeg, 1);
    corrupt["frames"][0]["sha256"] = json!("0".repeat(64));
    let upload = a.begin(corrupt).await["upload_id"].clone();
    a.fill(&upload, 0, 0, jpeg).await;
    assert_eq!(
        a.command(json!({"command":"commit_camera_observation","upload_id":upload}))
            .await["error"],
        "camera frame SHA-256 mismatch"
    );
    let fake = [255, 216, 1, 2, 255, 217];
    let upload = a
        .begin(descriptor(Uuid::new_v4(), revision(), &fake, 1))
        .await["upload_id"]
        .clone();
    a.fill(&upload, 0, 0, &fake).await;
    assert_eq!(
        a.command(json!({"command":"commit_camera_observation","upload_id":upload}))
            .await["code"],
        "camera_rejected"
    );
    let upload = a
        .begin(descriptor(Uuid::new_v4(), revision(), jpeg, 1))
        .await["upload_id"]
        .clone();
    a.fill(&upload, 0, 0, jpeg).await;
    enable(false);
    assert_eq!(
        a.command(json!({"command":"commit_camera_observation","upload_id":upload}))
            .await["code"],
        "camera_rejected"
    );
    a.abort(&upload).await;
    assert_eq!(app.at().through, head);
    enable(true);
    let upload = a
        .begin(descriptor(Uuid::new_v4(), revision(), jpeg, 1))
        .await["upload_id"]
        .clone();
    a.fill(&upload, 0, 0, jpeg).await;
    app.reset_character_context(app.timeline_selection(), CharacterId::Crazy, EventId::new())
        .unwrap();
    let reset_head = app.at().through;
    assert_eq!(
        a.command(json!({"command":"commit_camera_observation","upload_id":upload}))
            .await["code"],
        "camera_rejected"
    );
    assert_eq!(app.at().through, reset_head);
    a.abort(&upload).await;
    let upload = a
        .begin(descriptor(Uuid::new_v4(), revision(), jpeg, 1))
        .await["upload_id"]
        .clone();
    a.fill(&upload, 0, 0, jpeg).await;
    drop(a);
    let mut resumed = Client::connect(address).await;
    assert_eq!(resumed.command(json!({"command":"resume","session_id":hello["session_id"],"session_token":hello["session_token"]})).await["type"],"session_resumed");
    assert_eq!(
        resumed
            .command(json!({"command":"commit_camera_observation","upload_id":upload}))
            .await["code"],
        "camera_rejected"
    );
    assert_eq!(resumed.command(commit).await["replayed"], true);
    assert_eq!(app.at().through, reset_head);
    SettingsApi::edit::<neuromita::settings::GameLinkSettings>(|v| v.ignore_requests = true)
        .unwrap();
    let player_event = Uuid::new_v4();
    let published = resumed.command(json!({"command":"publish_message","event_id":player_event,"occurred_at_unix_ms":200,"character":"Crazy","content":"hello while blocked"})).await;
    assert_eq!(published["type"], "published", "{published}");
    assert_eq!(app.at().through, reset_head + 1);
    let rejected = resumed
        .command(json!({"command":"reply","character":"Crazy","message_id":player_event}))
        .await;
    assert_eq!(
        rejected["error"],
        "generation requests from the game are disabled"
    );
    assert!(
        timeout(Duration::from_millis(50), calls.recv())
            .await
            .is_err()
    );
    drop(resumed);
    drop(b);
    app.shutdown().await.unwrap();
}
