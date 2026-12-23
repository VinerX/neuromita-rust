use std::{num::NonZeroUsize, sync::Arc, time::Duration};

use neuromita::{
    app::{ApplicationConfig, ApplicationLifecycle, RuntimeLimits},
    character::CharacterId,
    generation::{
        GenerationPreset, GenerationProvider, ProviderTemplate, ResponseGenerator, ToolSettings,
        gemini::{GeminiProvider, GeminiRequestOptions, GeminiTemplate, GenerationSettings},
    },
    request::{RequestOutcome, RequestState},
    settings::SettingsApi,
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    time::timeout,
};

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn read_request(stream: &mut BufReader<TcpStream>) -> Value {
    let mut length = None;
    loop {
        let mut line = String::new();
        assert!(stream.read_line(&mut line).await.unwrap() > 0);
        if line == "\r\n" {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = Some(value.trim().parse::<usize>().unwrap());
        }
    }
    let mut data = vec![0; length.expect("Content-Length header")];
    stream.read_exact(&mut data).await.unwrap();
    serde_json::from_slice(&data).unwrap()
}

async fn respond(stream: &mut BufReader<TcpStream>, payload: &[Value], streaming: bool) {
    let data = if streaming {
        payload
            .iter()
            .map(|value| format!("data: {value}\r\n\r\n"))
            .collect::<String>()
    } else {
        payload[0].to_string()
    };
    let mime = if streaming {
        "text/event-stream"
    } else {
        "application/json"
    };
    stream.get_mut().write_all(format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        data.len()
    ).as_bytes()).await.unwrap();
    for fragment in data.as_bytes().chunks(11) {
        stream.get_mut().write_all(fragment).await.unwrap();
    }
}

fn limits() -> RuntimeLimits {
    let limit = |n| NonZeroUsize::new(n).unwrap();
    RuntimeLimits {
        request_queue: limit(4),
        discovery_buffer: limit(16),
        character_commands: limit(16),
        presenter_updates: limit(16),
        retained_finished: limit(8),
    }
}

fn native_call(id: bool) -> Value {
    let mut call = json!({"name":"calculator","args":{"expression":"2+3"}});
    if id {
        call["id"] = json!("call_123");
    }
    json!({"candidates":[{"finishReason":"STOP","content":{"role":"model","parts":[
        {"text":"internal thought","thought":true,"thoughtSignature":"thought_signature_1"},
        {"functionCall":call,"thoughtSignature":"tool_signature_2"}
    ]}}]})
}

fn completed() -> Value {
    json!({"candidates":[{"finishReason":"STOP","content":{"role":"model","parts":[
        {"text":"{\"segments\":[{\"text\":\"5\"}]}"}
    ]}}]})
}

async fn scene_skill_session() -> (ApplicationLifecycle, TcpListener, BufReader<TcpStream>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let template = GeminiTemplate::new(
        &format!("http://{}/", listener.local_addr().unwrap()),
        "mock",
        "test-key",
        GenerationSettings::new(0.2, 256, Duration::from_secs(8)).unwrap(),
    )
    .unwrap()
    .with_options(GeminiRequestOptions {
        stream: false,
        max_retries: 0,
        ..GeminiRequestOptions::default()
    })
    .unwrap();
    let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
    let mut config = ApplicationConfig::minimal(
        GenerationPreset::new(ProviderTemplate::Gemini(template)),
        ResponseGenerator::new([provider]).unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    );
    config.game_link = Some(neuromita::game_link::GameLinkConfig::new(
        "127.0.0.1:0".parse().unwrap(),
    ));
    let app = ApplicationLifecycle::start(config).await.unwrap();
    SettingsApi::edit::<ToolSettings>(|tools| {
        tools.enabled = true;
        tools.load_skill = true;
        tools.memory_search = false;
    })
    .unwrap();
    let mut game = BufReader::new(
        TcpStream::connect(app.game_link().unwrap().address())
            .await
            .unwrap(),
    );
    game.get_mut()
        .write_all(b"{\"action\":\"hello\",\"client_role\":\"game\"}\n")
        .await
        .unwrap();

    assert_eq!(
        receive(&mut game, "hello_ack").await["owns_player_input"],
        true
    );
    (app, listener, game)
}

async fn receive(game: &mut BufReader<TcpStream>, kind: &str) -> Value {
    timeout(Duration::from_secs(10), async {
        loop {
            let mut line = String::new();
            assert_ne!(game.read_line(&mut line).await.unwrap(), 0);
            let frame: Value = serde_json::from_str(&line).unwrap();
            if frame["type"] == kind {
                return frame;
            }
        }
    })
    .await
    .expect("GameLink response")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Use NEUROMITA_SCENE_SKILLS from SceneSkillPlayModeTests"]
async fn unity_play_mode_easel_catalog_reaches_the_model() {
    let _guard = SERIAL.lock().await;
    let input = std::fs::read_to_string(std::env::var("NEUROMITA_SCENE_SKILLS").unwrap()).unwrap();
    let expected = [
        ("SkillStudioA", true),
        ("SkillStudioB", true),
        ("SkillStudioB", false),
        ("SkillEmpty", false),
        ("SkillStudioA", true),
    ];
    assert_eq!(input.lines().count(), expected.len());
    let (app, listener, mut game) = scene_skill_session().await;
    for (wire, (room, available)) in input.lines().zip(expected) {
        let task: Value = serde_json::from_str(wire).unwrap();
        assert_eq!(task["action"], "create_task");
        assert_eq!(task["context"]["worldMita"], room);
        assert_eq!(task["context"]["prompt_contract_version"], 2);
        let catalog = task["context"]["skills_catalog"].as_array().unwrap();
        let easel = catalog.iter().find(|item| item["id"] == "easel");
        assert_eq!(easel.is_some(), available);
        game.get_mut()
            .write_all(format!("{wire}\n").as_bytes())
            .await
            .unwrap();
        let pending = receive(&mut game, "task_update").await;
        assert_eq!(pending["status"], "PENDING", "{pending}");
        for followup in [false, true] {
            let (socket, _) = timeout(Duration::from_secs(10), listener.accept())
                .await
                .unwrap()
                .unwrap();
            let mut client = BufReader::new(socket);
            let request = read_request(&mut client).await;
            let body = request.to_string();
            assert_eq!(
                body.contains("Available: easel (skill easel)"),
                available,
                "{room}"
            );
            assert_eq!(body.contains("[skill:easel]"), followup, "{room}");
            assert_eq!(
                body.contains("When the current scene offers an easel"),
                followup,
                "{room}"
            );
            if !available || followup {
                if let Some(skill) = easel {
                    let result = request["contents"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .flat_map(|message| message["parts"].as_array().unwrap())
                        .find_map(|part| part["functionResponse"]["response"]["result"].as_str())
                        .unwrap();
                    assert!(result.contains(skill["body"].as_str().unwrap().trim()));
                }
                respond(&mut client, &[completed()], false).await;
                break;
            }
            assert!(request["tools"].to_string().contains("load_skill"));
            let mut call = native_call(true);
            call["candidates"][0]["content"]["parts"][1]["functionCall"] =
                json!({"name":"load_skill","args":{"id":"easel"},"id":"easel_call"});
            respond(&mut client, &[call], false).await;
        }
        let done = receive(&mut game, "task_update").await;
        assert_eq!(done["uid"], pending["uid"]);
        assert_eq!(done["status"], "SUCCESS", "{done}");
    }
    drop(game);
    app.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unity_scene_skills_are_loaded_only_for_the_current_turn() {
    let _guard = SERIAL.lock().await;
    let (app, listener, mut game) = scene_skill_session().await;
    for (room, state, marker) in [
        ("studio", "available", "studio-only-instructions"),
        ("bedroom", "available", "bedroom-only-instructions"),
        ("empty", "unavailable", "blocked-instructions"),
        ("unsigned", "missing", ""),
        ("legacy", "legacy", "legacy-only-instructions"),
        ("gone", "absent", ""),
    ] {
        let mut context = json!({"worldMita":room, "skills_scope":room});
        if state != "absent" {
            context["skills_catalog"] = json!([{
                "id":"tv","title":"Television","description":"current television","body":marker
            }]);
            if state == "missing" {
                context["skills_catalog"] = json!([]);
            }
            if state != "legacy" {
                context["prompt_contract_version"] = json!(2);
                context["scene_mechanics"] = json!([{"mechanic":"tv","skill":"tv","state":state}]);
            }
        }
        let task = json!({
            "action":"create_task","req_id":uuid::Uuid::new_v4(),"type":"answer",
            "character":"Kind","sender":"Player","participants":["Kind"],
            "data":{"message":format!("Check the room {room}")},"context":context
        });
        game.get_mut()
            .write_all(format!("{task}\n").as_bytes())
            .await
            .unwrap();
        assert_eq!(receive(&mut game, "task_update").await["status"], "PENDING");
        let allowed = matches!(state, "available" | "legacy");
        for followup in [false, true] {
            let (socket, _) = timeout(Duration::from_secs(10), listener.accept())
                .await
                .unwrap()
                .unwrap();
            let mut client = BufReader::new(socket);
            let request = read_request(&mut client).await;
            let body = request.to_string();
            assert_eq!(
                request["tools"].to_string().contains("load_skill"),
                allowed,
                "{room}"
            );
            assert_eq!(body.contains("[SKILLS]"), allowed, "{room}");
            assert_eq!(
                body.contains("Unity Scene Mechanics"),
                matches!(state, "available" | "missing"),
                "{room}"
            );
            assert_eq!(
                body.contains("skill tv was not delivered"),
                state == "missing",
                "{room}"
            );
            for instruction in [
                "studio-only-instructions",
                "bedroom-only-instructions",
                "blocked-instructions",
                "legacy-only-instructions",
            ] {
                assert_eq!(
                    body.contains(instruction),
                    followup && marker == instruction,
                    "{room} followup={followup} instruction={instruction}"
                );
            }
            if !allowed || followup {
                assert_eq!(body.contains("functionResponse"), followup);
                respond(&mut client, &[completed()], false).await;
                break;
            }
            let mut call = native_call(true);
            call["candidates"][0]["content"]["parts"][1]["functionCall"] =
                json!({"name":"load_skill","args":{"id":"tv"},"id":"scene_call"});
            respond(&mut client, &[call], false).await;
        }
        let result = receive(&mut game, "task_update").await;
        assert_eq!(result["status"], "SUCCESS", "{room} {result}");
    }
    drop(game);
    app.shutdown().await.unwrap();
}

async fn scenario(streaming: bool, with_id: bool, split_thoughts: bool) {
    let _guard = SERIAL.lock().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        for first in [true, false] {
            let (socket, _) = timeout(Duration::from_secs(5), listener.accept())
                .await
                .unwrap()
                .unwrap();
            let mut client = BufReader::new(socket);
            let request = read_request(&mut client).await;
            assert_eq!(
                request["tools"][0]["functionDeclarations"][0]["name"],
                "calculator"
            );
            assert_eq!(
                request["tools"][0]["functionDeclarations"][0]["parametersJsonSchema"]["type"],
                "object"
            );
            assert!(
                request["tools"][0]["functionDeclarations"][0]
                    .get("parameters")
                    .is_none()
            );
            assert_eq!(
                request["toolConfig"]["functionCallingConfig"]["mode"],
                "AUTO"
            );
            assert!(
                request["generationConfig"]
                    .get("responseMimeType")
                    .is_none()
            );
            assert!(request["generationConfig"].get("responseSchema").is_none());
            if first {
                assert!(!request["contents"].as_array().unwrap().iter().any(|part| {
                    part["parts"].as_array().is_some_and(|parts| {
                        parts.iter().any(|p| p.get("functionResponse").is_some())
                    })
                }));
                if split_thoughts {
                    let response = native_call(with_id);
                    let parts = response["candidates"][0]["content"]["parts"]
                        .as_array()
                        .unwrap();
                    let thought = parts[0].clone();
                    let tool = parts[1].clone();
                    respond(&mut client, &[
                        json!({"candidates":[{"content":{"role":"model","parts":[thought]}}]}),
                        json!({"candidates":[{"finishReason":"STOP","content":{"role":"model","parts":[tool]}}]})
                    ], streaming).await;
                } else {
                    respond(&mut client, &[native_call(with_id)], streaming).await;
                }
            } else {
                let contents = request["contents"].as_array().unwrap();
                let model = contents
                    .iter()
                    .find(|c| {
                        c["parts"].as_array().is_some_and(|parts| {
                            parts.iter().any(|p| p.get("functionCall").is_some())
                        })
                    })
                    .expect("original functionCall replayed");
                assert_eq!(model["parts"][0]["thoughtSignature"], "thought_signature_1");
                assert_eq!(model["parts"][1]["thoughtSignature"], "tool_signature_2");
                assert_eq!(model["parts"][1]["functionCall"]["id"].is_string(), with_id);
                let response = contents
                    .iter()
                    .find(|c| {
                        c["parts"].as_array().is_some_and(|parts| {
                            parts.iter().any(|p| p.get("functionResponse").is_some())
                        })
                    })
                    .expect("functionResponse sent");
                assert_eq!(contents.last().unwrap(), response);
                assert_eq!(response["role"], "user");
                let tool = &response["parts"][0]["functionResponse"];
                assert_eq!(tool["name"], "calculator");
                assert_eq!(tool["id"].is_string(), with_id);
                assert!(tool["response"]["result"].as_str().unwrap().contains('5'));
                respond(&mut client, &[completed()], streaming).await;
            }
        }
    });
    let options = GeminiRequestOptions {
        stream: streaming,
        max_retries: 0,
        ..GeminiRequestOptions::default()
    };
    let template = GeminiTemplate::new(
        &base,
        "mock",
        "test-key",
        GenerationSettings::new(0.2, 256, Duration::from_secs(4)).unwrap(),
    )
    .unwrap()
    .with_options(options)
    .unwrap();
    let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
    let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
        GenerationPreset::new(ProviderTemplate::Gemini(template)),
        ResponseGenerator::new([provider]).unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    ))
    .await
    .unwrap();
    SettingsApi::edit::<ToolSettings>(|tools| {
        tools.enabled = true;
        tools.calculator = true;
        tools.memory_search = false;
        tools.max_depth = 2;
    })
    .unwrap();
    let request = app
        .presenter()
        .conversation
        .reply(CharacterId::Crazy, "calculate 2+3".into())
        .unwrap();
    let snapshot = timeout(Duration::from_secs(8), request.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(snapshot.state, RequestState::Finished(RequestOutcome::Success(ref r)) if r.text.as_ref() == "5"),
        "{snapshot:?}"
    );
    timeout(Duration::from_secs(8), server)
        .await
        .unwrap()
        .unwrap();
    app.shutdown().await.unwrap();
}

#[tokio::test]
async fn json_tool_with_id_and_thought_signature() {
    scenario(false, true, false).await
}
#[tokio::test]
async fn sse_tool_with_id_and_thought_signature() {
    scenario(true, true, false).await
}
#[tokio::test]
async fn sse_tool_preserves_thought_signature_from_prior_event() {
    scenario(true, true, true).await;
}

#[tokio::test]
async fn json_tool_without_optional_id() {
    scenario(false, false, false).await
}
#[tokio::test]
async fn sse_tool_without_optional_id() {
    scenario(true, false, false).await
}

async fn rejected(streaming: bool, frames: Vec<Value>, tool_enabled: bool, expected_error: &str) {
    let _guard = SERIAL.lock().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (socket, _) = timeout(Duration::from_secs(5), listener.accept())
            .await
            .unwrap()
            .unwrap();
        let mut client = BufReader::new(socket);
        let request = read_request(&mut client).await;
        assert_eq!(request["tools"].is_array(), tool_enabled);
        respond(&mut client, &frames, streaming).await;
    });
    let options = GeminiRequestOptions {
        stream: streaming,
        max_retries: 0,
        ..GeminiRequestOptions::default()
    };
    let template = GeminiTemplate::new(
        &base,
        "mock",
        "key",
        GenerationSettings::new(0.2, 128, Duration::from_secs(4)).unwrap(),
    )
    .unwrap()
    .with_options(options)
    .unwrap();
    let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
    let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
        GenerationPreset::new(ProviderTemplate::Gemini(template)),
        ResponseGenerator::new([provider]).unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    ))
    .await
    .unwrap();
    SettingsApi::edit::<ToolSettings>(|tools| {
        tools.enabled = tool_enabled;
        tools.calculator = tool_enabled;
        tools.memory_search = false;
        tools.max_depth = 2;
    })
    .unwrap();
    let request = app
        .presenter()
        .conversation
        .reply(CharacterId::Crazy, "calculate".into())
        .unwrap();
    let snapshot = timeout(Duration::from_secs(8), request.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(
            snapshot.state,
            RequestState::Finished(RequestOutcome::TextGenerationFailed(_))
        ),
        "{snapshot:?}"
    );
    assert!(
        format!("{:?}", snapshot.state).contains(expected_error),
        "{snapshot:?}"
    );
    timeout(Duration::from_secs(8), server)
        .await
        .unwrap()
        .unwrap();
    app.shutdown().await.unwrap();
}

#[tokio::test]
async fn two_calls_rejected_as_whole_turn() {
    let c = json!({"name":"calculator","args":{"expression":"2+3"}});
    rejected(false, vec![json!({"candidates":[{"finishReason":"STOP","content":{"parts":[{"functionCall":c},{"functionCall":c}]}}]})], true, "mixed").await;
}
#[tokio::test]
async fn native_and_spoken_text_cannot_mix() {
    rejected(false, vec![json!({"candidates":[{"finishReason":"STOP","content":{"parts":[{"text":"unaccepted"},{"functionCall":{"name":"calculator","args":{"expression":"2+3"}}}]}}]})], true, "mixed").await;
}
#[tokio::test]
async fn partial_arguments_rejected() {
    rejected(true, vec![json!({"candidates":[{"finishReason":"STOP","content":{"parts":[{"functionCall":{"name":"calculator","partialArgs":[{"jsonPath":"$.expression","stringValue":"2+3"}],"willContinue":false}}]}}]})], true, "partial").await;
}
#[tokio::test]
async fn tool_disabled_fails_closed() {
    rejected(
        false,
        vec![native_call(true)],
        false,
        "disabled or unknown tool",
    )
    .await;
}
#[tokio::test]
async fn malformed_args_rejected() {
    rejected(false, vec![json!({"candidates":[{"finishReason":"STOP","content":{"parts":[{"functionCall":{"name":"calculator","args":"2+3"}}]}}]})], true, "invalid").await;
}
#[tokio::test]
async fn incomplete_stream_rejected() {
    rejected(true, vec![json!({"candidates":[{"content":{"parts":[{"functionCall":{"name":"calculator","args":{"expression":"2+3"}}}]}}]})], true, "terminated before completion").await;
}
