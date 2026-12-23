use super::*;
use crate::generation::{PresetCatalog, PresetId};

async fn respond(listener: &TcpListener, name: &str, text: &str) -> Value {
    let (mut socket, _, payload) = read_failover_request(listener).await;
    reply_text(&mut socket, name, text).await;
    payload
}

async fn reply_text(socket: &mut BufReader<tokio::net::TcpStream>, name: &str, text: &str) {
    let answer = json!({"segments":[{"text":text}]}).to_string();
    let body = match name {
        "gemini" => {
            json!({"candidates":[{"content":{"role":"model","parts":[{"text":answer}]},"finishReason":"STOP"}]})
        }
        "responses" => {
            json!({"status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":answer}]}]})
        }
        _ => {
            json!({"choices":[{"finish_reason":"stop","message":{"role":"assistant","content":answer}}]})
        }
    };
    failover_reply(socket, "200 OK", "application/json", &body.to_string()).await;
}

#[tokio::test]
async fn separate_caption_receives_only_current_frames_and_revocation_stops_dispatch() {
    for name in ["gemini", "chat", "responses"] {
        let directory = std::env::temp_dir().join(format!("nm-vision-{}", Uuid::new_v4()));
        let assets = Arc::new(TimelineAssetStore::new(directory.join("assets"), 1024).unwrap());
        let mut store = TimelineStore::new();
        let branch = BranchId::new();
        store.create_session(SessionId::new(), branch).unwrap();
        let mut events = Vec::new();
        for bytes in ["old-private-image", "secret-binary-image"] {
            let image = assets
                .import("image/png", Cursor::new(bytes.as_bytes()))
                .unwrap();
            let mut draft = EventDraft::new(EventKind::PlayerMessage);
            draft.actor = Some("player".into());
            draft.observers.insert(CharacterId::Crazy);
            draft.payload.insert(
                "content".into(),
                json!([{"type":"text","text":"private-dialogue"},{"type":"image","asset":image}]),
            );
            events.push(draft);
        }
        let target = events[1].id;
        store
            .append(branch, 0, "image-fixture", json!({}), events)
            .unwrap();
        let view =
            TimelineMessageQueries::capture(&store, branch, CharacterId::Crazy, None).unwrap();
        let actor = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let vision = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (actor_provider, actor_preset) =
            provider("chat", &format!("http://{}/", actor.local_addr().unwrap()));
        let (caption_provider, caption_preset) =
            provider(name, &format!("http://{}/", vision.local_addr().unwrap()));
        let caption_preset = if let ProviderTemplate::Gemini(template) = caption_preset.template() {
            let options = crate::generation::gemini::GeminiRequestOptions {
                max_retries: 1,
                ..Default::default()
            };
            GenerationPreset::new(ProviderTemplate::Gemini(
                template.clone().with_options(options).unwrap(),
            ))
        } else {
            caption_preset
        };
        let catalog =
            PresetCatalog::new([(PresetId(0), actor_preset), (PresetId(1), caption_preset)].into());
        assert!(catalog.select_vision(0, Some(PresetId(99))).is_err());
        let rev = catalog.select_vision(0, Some(PresetId(1))).unwrap();
        let preset = catalog
            .assigned_model(CharacterId::Crazy, None)
            .2
            .unwrap()
            .unwrap();
        let generator = ResponseGenerator::new(if name == "gemini" {
            vec![actor_provider, caption_provider]
        } else {
            vec![actor_provider]
        })
        .unwrap();
        let request = || {
            GenerationRequest::new(
                context(view.clone(), branch, target),
                preset.clone(),
                Some("private-memory".into()),
            )
            .with_image_history(false, 4)
            .with_assets(Some(assets.clone()))
        };
        let mut observation = Observe::default();
        let (result, vision_json, actor_json) = tokio::join!(
            generator.generate_observed(request(), &mut observation),
            async {
                if name == "gemini" {
                    let (mut socket, _, first) = read_failover_request(&vision).await;
                    failover_reply(
                        &mut socket,
                        "503 Service Unavailable",
                        "application/json",
                        "{}",
                    )
                    .await;
                    let second = respond(&vision, name, "blue cup").await;
                    assert_eq!(first, second);
                    second
                } else {
                    respond(&vision, name, "blue cup").await
                }
            },
            respond(&actor, "chat", "final reply"),
        );
        let answer = result.unwrap();
        assert_eq!(answer.text().as_ref(), "final reply");
        assert!(
            matches!(answer.effects(), [crate::turn::ResponseEffect::DescribeImage(source, text)]
            if source.event == target && text == "blue cup")
        );
        let caption = vision_json.to_string();
        let main = actor_json.to_string();
        assert_eq!(caption.matches("c2VjcmV0LWJpbmFyeS1pbWFnZQ==").count(), 1);
        assert!(!caption.contains("private-dialogue") && !caption.contains("private-memory"));
        assert!(!caption.contains("b2xkLXByaXZhdGUtaW1hZ2U=") && !caption.contains("tools"));
        assert!(main.contains("private-dialogue") && main.contains("blue cup"));
        assert!(
            !main.contains("image_url")
                && !main.contains("base64")
                && !main.contains("image_description")
        );
        assert_eq!(observation.0.len(), 1);
        assert!(catalog.select_vision(0, None).is_err());
        let revoke = async {
            let (mut socket, _, _) = read_failover_request(&vision).await;
            catalog.select_vision(rev, None).unwrap();
            reply_text(&mut socket, name, "stale").await;
        };
        let (late, ()) = tokio::join!(generator.generate(request()), revoke);
        assert!(late.is_err());
        assert!(generator.generate(request()).await.is_err());
        for listener in [&actor, &vision] {
            assert!(
                tokio::time::timeout(Duration::from_millis(80), listener.accept())
                    .await
                    .is_err()
            );
        }
        std::fs::remove_dir_all(directory).unwrap();
    }
}

#[tokio::test]
async fn camera_sequence_is_described_once_without_captioning_the_wrong_event() {
    let directory = std::env::temp_dir().join(format!("nm-vision-seq-{}", Uuid::new_v4()));
    let assets = Arc::new(TimelineAssetStore::new(directory.join("assets"), 1024).unwrap());
    let first = assets.import("image/png", Cursor::new(b"first")).unwrap();
    let last = assets.import("image/png", Cursor::new(b"last")).unwrap();
    let branch = BranchId::new();
    let mut store = TimelineStore::new();
    store.create_session(SessionId::new(), branch).unwrap();
    let mut player = EventDraft::new(EventKind::PlayerMessage);
    player.actor = Some("player".into());
    player.observers.insert(CharacterId::Crazy);
    player
        .payload
        .insert("content".into(), json!("private-question"));
    let target = player.id;
    let mut camera = EventDraft::new(EventKind::CharacterObservation);
    camera.actor = Some("Crazy".into());
    camera.observers.insert(CharacterId::Crazy);
    camera.payload.insert(
        "content".into(),
        json!([{"type":"text","text":"private-camera-context"},
        {"type":"image","asset":first},{"type":"image","asset":last}]),
    );
    let observation = camera.id;
    store
        .append(branch, 0, "sequence", json!({}), vec![camera, player])
        .unwrap();
    let view = TimelineMessageQueries::capture(&store, branch, CharacterId::Crazy, None).unwrap();
    let mut ctx = context(view, branch, target);
    ctx.runtime_context = Some(Arc::new(crate::game_context::GameRuntimeContext {
        executor: crate::game_context::GameExecutor::Unity,
        current_observation: Some(observation),
        ..Default::default()
    }));
    let actor = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let vision = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (api, main) = provider("chat", &format!("http://{}/", actor.local_addr().unwrap()));
    let (_, caption) = provider("chat", &format!("http://{}/", vision.local_addr().unwrap()));
    let catalog = PresetCatalog::new([(PresetId(0), main), (PresetId(1), caption)].into());
    catalog.select_vision(0, Some(PresetId(1))).unwrap();
    let preset = catalog
        .assigned_model(CharacterId::Crazy, None)
        .2
        .unwrap()
        .unwrap();
    let generator = ResponseGenerator::new([api]).unwrap();
    let request = GenerationRequest::new(ctx, preset, None)
        .with_image_history(true, 4)
        .with_assets(Some(assets));
    let (result, vision_json, main_json) = tokio::join!(
        generator.generate(request),
        respond(&vision, "chat", "walking left"),
        respond(&actor, "chat", "observed"),
    );
    let caption = vision_json.to_string();
    assert!(caption.find("Zmlyc3Q=").unwrap() < caption.find("bGFzdA==").unwrap());
    assert!(!caption.contains("private-"));
    assert!(main_json.to_string().contains("walking left"));
    assert!(!main_json.to_string().contains("image_url"));
    assert!(result.unwrap().effects().is_empty());
    std::fs::remove_dir_all(directory).unwrap();
}
