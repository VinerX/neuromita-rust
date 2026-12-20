use neuromita::generation;
#[path = "../src/game_link/unity/cartridge.rs"]
pub mod cartridge;
#[path = "../src/game_link/unity/cartridge_runtime.rs"]
pub mod cartridge_runtime;

use cartridge_runtime::{Failure, Model, Runtime, Turn};
use generation::{
    PresetDefinition,
    openai::{OpenAiPresetDefinition, OpenAiProtocol},
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    task::JoinHandle,
};

fn packet() -> Value {
    json!({"action":"create_task","type":"answer","sender":"Player","character":"Cartridge_probe",
         "participants":[],"data":{"message":"valid-cart"},
         "context":{"cartridge":{"version":1,"catalog":{"version":1,"cartridges":[
             {"id":"probe","title":"Synthetic","record":"Record","prompt":"Synthetic cartridge."}
         ]},"id":"probe","session":"synthetic","ai_enabled":true}},
         "req_id":"33333ef2-4186-5676-90c4-739971624489"})
}

fn decode(p: &Value) -> Turn {
    Turn::decode(p).unwrap().unwrap()
}

fn model(url: String, protocol: OpenAiProtocol) -> Model {
    let catalog = generation::PresetCatalog::new(Default::default());
    assert!(Model::active(&catalog).is_err());
    let definition = PresetDefinition::OpenAi(OpenAiPresetDefinition {
        protocol,
        endpoint: url,
        model: "offline".into(),
        credential: None,
        temperature: 0.2,
        max_output_tokens: 128,
        timeout_ms: 5000,
        options: protocol.options(),
        transforms: vec![],
    });
    let id = catalog
        .create(generation::PresetRecord {
            definition,
            name: "Synthetic".into(),
            resilience: Default::default(),
        })
        .unwrap();
    catalog.select_active(None, Some(id)).unwrap();
    Model::active(&catalog).unwrap()
}

// One synthetic HTTP exchange over real TCP. No application profile or server.
async fn serve(output: Value) -> (Model, JoinHandle<Value>) {
    let (url, server) =
        exchange(json!({"choices":[{"message":{"content":output.to_string()}}]})).await;
    (
        model(
            format!("{url}v1/chat/completions"),
            OpenAiProtocol::Compatible,
        ),
        server,
    )
}

async fn exchange(output: Value) -> (String, JoinHandle<Value>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut reader = BufReader::new(socket);
        let mut line = String::new();
        let mut size = None;
        loop {
            line.clear();
            assert!(reader.read_line(&mut line).await.unwrap() > 0);
            if line == "\r\n" {
                break;
            }
            if let Some((name, n)) = line.split_once(':')
                && name.eq_ignore_ascii_case("content-length")
            {
                size = Some(n.trim().parse::<usize>().unwrap());
            }
        }
        let mut bytes = vec![0; size.unwrap()];
        reader.read_exact(&mut bytes).await.unwrap();
        let request: Value = serde_json::from_slice(&bytes).unwrap();
        let body = output.to_string();
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        reader.get_mut().write_all(reply.as_bytes()).await.unwrap();
        request
    });
    (url, server)
}

async fn answer(runtime: &mut Runtime, packet: &Value) -> (Value, Value) {
    let (model, server) = serve(
        json!({"segments":[{"text":"One","target":"Player","intents":["unsafe"],"voice":"other"},
        {"text":"Two","command":"do it"},{"intent":"use"}],"tools":[{}],"effects":["x"]}),
    )
    .await;
    let (_, job) = runtime.start(decode(packet), model);
    let reply = job.run("", || true).await.ok().unwrap().commit().unwrap();
    (reply, server.await.unwrap())
}

#[tokio::test]
async fn dynamic_turn_strips_side_effects_and_reuses_only_its_history() {
    let mut runtime = Runtime::default();
    let mut p = packet();
    p["participants"] = json!(["Private"]);
    p["context"]["memory"] = json!("not for model");
    let (result, first) = answer(&mut runtime, &p).await;
    assert_eq!(
        result,
        json!({"response":"One Two","segments":[{"text":"One","target":"Player"},{"text":"Two"}]})
    );
    assert_eq!(first["messages"].as_array().unwrap().len(), 2);
    assert_eq!(
        first["messages"][1],
        json!({"role":"user","content":"valid-cart"})
    );
    assert!(
        first["messages"][0]["content"]
            .as_str()
            .unwrap()
            .starts_with("Synthetic cartridge.\n")
    );
    assert_eq!(first["stream"], false);
    assert!(first.get("tools").is_none());
    for secret in [
        "Private",
        "not for model",
        "synthetic",
        "Record",
        "Cartridge_probe",
    ] {
        assert!(!first.to_string().contains(secret));
    }
    p["req_id"] = json!("turn-2");
    p["context"]["cartridge"]["session"] = json!("next");
    p["context"]["cartridge"]["group_dialogue"] = json!(true);
    p["participants"] = json!(["Alpha", "Beta"]);
    p["data"]["message"] = json!("Next");
    let (_, next) = answer(&mut runtime, &p).await;
    assert_eq!(
        next["messages"][1]["content"],
        "Present speakers: Alpha, Beta"
    );
    assert_eq!(next["messages"][2]["content"], "valid-cart");
    assert_eq!(
        next["messages"][3],
        json!({"role":"assistant","content":"One Two"})
    );
    assert_eq!(next["messages"][4]["content"], "Next");
    p["req_id"] = json!("turn-3");
    p["character"] = json!("Cart_divan");
    p["context"]["cartridge"]["catalog"]["cartridges"][0]["legacyCharacter"] = json!("Cart_divan");
    let (_, other) = answer(&mut runtime, &p).await;
    assert_eq!(other["messages"].as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn rejected_or_expired_work_does_not_change_history() {
    let mut runtime = Runtime::default();
    let mut p = packet();
    let (m, server) = serve(json!({"segments":[{"text":"late"}]})).await;
    let (stamp, job) = runtime.start(decode(&p), m);
    let reply = job.run("", || true).await.ok().unwrap();
    server.await.unwrap();
    assert!(stamp.current());
    assert!(!stamp.current_at(Instant::now() + Duration::from_secs(86401)));
    let after = Instant::now() + Duration::from_secs(30 * 86400 + 1);
    assert!(!stamp.expired(after, false));
    assert!(stamp.expired(after, true));
    assert!(!stamp.expired(Instant::now() + Duration::from_secs(29 * 86400), true));
    p["context"]["cartridge"]["session"] = json!("new");
    p["req_id"] = json!("2");
    let (m, server) = serve(json!({"segments":[{"intent":"only"}]})).await;
    let (_, job) = runtime.start(decode(&p), m);
    assert!(!stamp.current());
    assert!(reply.commit().is_none());
    assert!(matches!(
        job.run("", || true).await,
        Err(Failure::Generation)
    ));
    server.await.unwrap();
    p["req_id"] = json!("3");
    let (_, request) = answer(&mut runtime, &p).await;
    assert_eq!(request["messages"].as_array().unwrap().len(), 2);
}

#[test]
fn rejects_before_provider_and_leaves_ordinary_tasks_alone() {
    let mut p = packet();
    p["context"]["cartridge"]["ai_enabled"] = json!(false);
    assert!(Turn::decode(&p).is_err());
    p["character"] = json!("Kind");
    assert!(Turn::decode(&p).unwrap().is_none());
    p["character"] = json!("Cartridge_other");
    p["context"]["cartridge"]["ai_enabled"] = json!(true);
    assert!(Turn::decode(&p).is_err());
    p["character"] = json!("Cartridge_probe");
    p["type"] = json!("game_master_observe");
    assert!(Turn::decode(&p).is_err());
}

#[tokio::test]
async fn reconnect_replays_only_same_semantic_packet_and_restore_revokes_delivery() {
    use cartridge_runtime::Receipt;
    let mut runtime = Runtime::default();
    let mut packet = packet();
    let mut retry = packet.clone();
    packet["session_id"] = json!("first");
    retry["session_id"] = json!("second");
    retry["client_role"] = json!("game");
    let mut receipt = Receipt::capture(&mut packet).unwrap();
    let (model, server) = serve(json!({"segments":[{"text":"reply"}]})).await;
    let (stamp, job) = runtime.start(decode(&packet), model);
    receipt.bind(stamp);
    let same = Receipt::capture(&mut retry).unwrap();
    receipt.check_retry(&same).unwrap();
    let result = job.run("", || true).await.unwrap().commit().unwrap();
    server.await.unwrap();
    assert_eq!(result["response"], "reply");
    receipt.check_retry(&same).unwrap();
    retry["context"]["cartridge"]["session"] = json!("reinserted");
    assert!(
        receipt
            .check_retry(&Receipt::capture(&mut retry).unwrap())
            .is_err()
    );
    let saved = runtime.snapshot().unwrap();
    assert_eq!(saved["Cartridge_probe"].as_array().unwrap().len(), 2);
    assert!(
        runtime
            .restore(&json!({"Cartridge_probe":[{"role":"system","content":"bad"}]}))
            .is_err()
    );
    assert!(receipt.current());
    runtime.restore(&saved).unwrap();
    assert!(receipt.check_retry(&same).is_err());
    retry["req_id"] = json!(4);
    let (_, request) = answer(&mut runtime, &retry).await;
    assert_eq!(request["messages"][2]["content"], "reply");
}

#[tokio::test]
async fn prompt_reserves_user_space_by_unicode_scalar_and_enforces_history_window() {
    let mut runtime = Runtime::default();
    let mut p = packet();
    let row = &mut p["context"]["cartridge"]["catalog"]["cartridges"][0];
    row["contextCharacters"] = json!(1100);
    row["historyMessages"] = json!(2);
    p["data"]["message"] = json!("🚀".repeat(2200));
    p["context"]["cartridge"]["group_dialogue"] = json!(true);
    p["participants"] = json!(["A".repeat(200)]);
    let (model, server) = serve(json!({"segments":[{"text":"ok"}]})).await;
    let (_, job) = runtime.start(decode(&p), model);
    job.run(&"B".repeat(100), || true)
        .await
        .unwrap()
        .commit()
        .unwrap();
    let req = server.await.unwrap();
    let count = |i: usize| {
        req["messages"][i]["content"]
            .as_str()
            .unwrap()
            .chars()
            .count()
    };
    assert_eq!(count(1), 64);
    assert_eq!(count(2), 32);
    assert_eq!(count(3), 1100 - count(0) - 128);
    p["req_id"] = json!("again");
    p["data"]["message"] = json!("small");
    answer(&mut runtime, &p).await;
    let saved = runtime.snapshot().unwrap();
    assert_eq!(
        saved["Cartridge_probe"],
        json!([{"role":"user","content":"small"},{"role":"assistant","content":"One Two"}])
    );
}

#[tokio::test]
async fn gemini_and_responses_ignore_thoughts_and_native_calls() {
    use generation::{CredentialReference, GeminiPresetDefinition, SecretKey};
    let text = json!({"segments":[{"text":"spoken"}]}).to_string();
    let (base, server) = exchange(json!({"candidates":[{"content":{"parts":[
        {"thought":true,"text":"private"},{"functionCall":{"name":"command"}},{"text":text}
    ]}}]}))
    .await;
    let gemini = Model::new(
        PresetDefinition::Gemini(GeminiPresetDefinition {
            options: Default::default(),
            transforms: vec![],
            endpoint: base,
            model: "offline".into(),
            credential: CredentialReference::Local("synthetic".into()),
            temperature: 0.2,
            max_output_tokens: 128,
            timeout_ms: 5000,
        }),
        Some(SecretKey::new("synthetic")),
    )
    .unwrap();
    let mut runtime = Runtime::default();
    let (_, job) = runtime.start(decode(&packet()), gemini);
    let result = job.run("", || true).await.unwrap().commit().unwrap();
    let body = server.await.unwrap();
    assert!(body.get("tools").is_none());
    assert_eq!(body["contents"][0]["parts"][0]["text"], "valid-cart");
    assert_eq!(result["response"], "spoken");
    let (base, server) = exchange(json!({"output":[{"type":"function_call","name":"ignore"},
        {"type":"message","content":[{"type":"output_text","text":text}]}]}))
    .await;
    let mut p = packet();
    p["req_id"] = json!("followup");
    let (_, job) = runtime.start(
        decode(&p),
        model(format!("{base}v1/responses"), OpenAiProtocol::Responses),
    );
    assert_eq!(
        job.run("", || true).await.unwrap().commit().unwrap(),
        result
    );
    let body = server.await.unwrap();
    assert!(body.get("tools").is_none());
    assert_eq!(body["input"][2]["content"], "spoken");
}

#[tokio::test]
async fn revoked_before_dispatch_never_contacts_provider() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let model = model(
        format!("http://{}/", listener.local_addr().unwrap()),
        OpenAiProtocol::Compatible,
    );
    let mut runtime = Runtime::default();
    let (_, job) = runtime.start(decode(&packet()), model);
    assert!(matches!(job.run("", || false).await, Err(Failure::Expired)));
    assert!(
        tokio::time::timeout(Duration::from_millis(10), listener.accept())
            .await
            .is_err()
    );
    assert_eq!(runtime.snapshot().unwrap()["Cartridge_probe"], json!([]));
}
