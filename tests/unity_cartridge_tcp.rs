use neuromita::generation;
#[path = "../src/game_link/unity/cartridge.rs"]
pub mod cartridge;
#[path = "../src/game_link/unity/cartridge_runtime.rs"]
pub mod cartridge_runtime;

use cartridge_runtime::{Failure, Runtime, Turn};
use generation::{GenerationError, PromptMessage, PromptRole, StructuredResponse};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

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

#[test]
fn only_player_answers_retain_the_current_cartridge_insertion_for_retry() {
    let mut p = packet();
    assert_eq!(decode(&p).player_insertion(), Some("synthetic"));
    p["sender"] = json!("Kind");
    assert_eq!(decode(&p).player_insertion(), None);
    p["sender"] = json!("player");
    p["type"] = json!("continue");
    assert_eq!(decode(&p).player_insertion(), None);
    p["type"] = json!("answer");
    p["context"]["cartridge"]["session"] = json!("reinserted");
    assert_eq!(decode(&p).player_insertion(), Some("reinserted"));
}

fn spoken(text: &str) -> StructuredResponse {
    StructuredResponse::spoken(text)
}

async fn answer(runtime: &mut Runtime, packet: &Value) -> (Value, Vec<PromptMessage>) {
    let (_, job) = runtime.start(decode(packet));
    let mut prompt = Vec::new();
    let reply = job
        .run(
            "",
            || true,
            |messages| {
                prompt = messages;
                let mut response = spoken("One");
                response.segments[0].target = Some("Player".into());
                response.segments[0].commands.push("forbidden".into());
                response.segments[0].emotions.push("ignored".into());
                response.memory_add = Some(vec!["private".into()]);
                response
                    .segments
                    .push(generation::ResponseSegment::spoken("Two"));
                std::future::ready(Ok(response))
            },
        )
        .await
        .unwrap()
        .commit()
        .unwrap();
    (reply, prompt)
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
    assert_eq!(first.len(), 2);
    assert_eq!(
        first[1],
        PromptMessage {
            role: PromptRole::User,
            text: "valid-cart".into()
        }
    );
    assert_eq!(first[0].role, PromptRole::System);
    assert!(first[0].text.starts_with("Synthetic cartridge.\n"));
    for secret in [
        "Private",
        "not for model",
        "synthetic",
        "Record",
        "Cartridge_probe",
    ] {
        assert!(first.iter().all(|m| !m.text.contains(secret)));
    }
    p["req_id"] = json!("turn-2");
    p["context"]["cartridge"]["session"] = json!("next");
    p["context"]["cartridge"]["group_dialogue"] = json!(true);
    p["participants"] = json!(["Alpha", "Beta"]);
    p["data"]["message"] = json!("Next");
    let (_, next) = answer(&mut runtime, &p).await;
    assert_eq!(&*next[1].text, "Present speakers: Alpha, Beta");
    assert_eq!(&*next[2].text, "valid-cart");
    assert_eq!(
        next[3],
        PromptMessage {
            role: PromptRole::Assistant,
            text: "One Two".into()
        }
    );
    assert_eq!(&*next[4].text, "Next");
    p["req_id"] = json!("turn-3");
    p["character"] = json!("Cart_divan");
    p["context"]["cartridge"]["catalog"]["cartridges"][0]["legacyCharacter"] = json!("Cart_divan");
    let (_, other) = answer(&mut runtime, &p).await;
    assert_eq!(other.len(), 3);
}

#[tokio::test]
async fn rejected_or_expired_work_does_not_change_history() {
    let mut runtime = Runtime::default();
    let mut p = packet();
    let (stamp, job) = runtime.start(decode(&p));
    let reply = job
        .run("", || true, |_| async { Ok(spoken("late")) })
        .await
        .unwrap();
    assert!(stamp.current());
    assert!(!stamp.current_at(Instant::now() + Duration::from_secs(86401)));
    let after = Instant::now() + Duration::from_secs(30 * 86400 + 1);
    assert!(!stamp.expired(after, false));
    assert!(stamp.expired(after, true));
    assert!(!stamp.expired(Instant::now() + Duration::from_secs(29 * 86400), true));
    p["context"]["cartridge"]["session"] = json!("new");
    p["req_id"] = json!("2");
    let (_, job) = runtime.start(decode(&p));
    assert!(!stamp.current());
    assert!(reply.commit().is_none());
    assert!(matches!(
        job.run("", || true, |_| async { Ok(StructuredResponse::default()) })
            .await,
        Err(Failure::Generation)
    ));

    p["req_id"] = json!("3");
    let (_, request) = answer(&mut runtime, &p).await;
    assert_eq!(request.len(), 2);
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
    let (stamp, job) = runtime.start(decode(&packet));
    receipt.bind(stamp);
    let same = Receipt::capture(&mut retry).unwrap();
    receipt.check_retry(&same).unwrap();
    let result = job
        .run("", || true, |_| async { Ok(spoken("reply")) })
        .await
        .unwrap()
        .commit()
        .unwrap();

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
    assert_eq!(&*request[2].text, "reply");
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
    let (_, job) = runtime.start(decode(&p));
    let mut req = vec![];
    job.run(
        &"B".repeat(100),
        || true,
        |messages| {
            req = messages;
            std::future::ready(Ok(spoken("ok")))
        },
    )
    .await
    .unwrap()
    .commit()
    .unwrap();
    let count = |i: usize| req[i].text.chars().count();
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
async fn revocation_on_either_side_of_generation_discards_output() {
    let mut runtime = Runtime::default();
    let (_, job) = runtime.start(decode(&packet()));
    assert!(matches!(
        job.run(
            "",
            || false,
            |_| async { panic!("revoked job reached provider") }
        )
        .await,
        Err(Failure::Expired)
    ));
    let (_, job) = runtime.start(decode(&packet()));
    let current = std::cell::Cell::new(true);
    let result = job
        .run(
            "",
            || current.get(),
            |_| async {
                current.set(false);
                Ok(spoken("late"))
            },
        )
        .await;
    assert!(matches!(result, Err(Failure::Expired)));
    assert_eq!(runtime.snapshot().unwrap()["Cartridge_probe"], json!([]));
}

#[tokio::test]
async fn failure_and_tool_only_responses_never_commit() {
    let mut runtime = Runtime::default();
    for output in [
        Err(GenerationError::DeadlineExceeded),
        Ok(serde_json::from_value(
            json!({"segments":[{"text":"unsafe"}],"tool_call":{"name":"reminder","args":{}}}),
        )
        .unwrap()),
    ] {
        let (_, job) = runtime.start(decode(&packet()));
        assert!(matches!(
            job.run("", || true, |_| std::future::ready(output)).await,
            Err(Failure::Generation)
        ));
    }
    assert_eq!(runtime.snapshot().unwrap()["Cartridge_probe"], json!([]));
}

#[test]
fn active_preset_is_global_and_never_uses_an_actor_override() {
    use generation::{
        GenerationPreset, PresetCatalog, ProviderTemplate,
        openai::{OpenAiPresetDefinition, OpenAiProtocol, OpenAiTemplate},
    };
    let catalog = PresetCatalog::new(Default::default());
    assert!(cartridge_runtime::active_preset(&catalog).is_err());
    let protocol = OpenAiProtocol::Compatible;
    let definition = OpenAiPresetDefinition {
        protocol,
        endpoint: "https://fixture.invalid/".into(),
        model: "fixture".into(),
        credential: None,
        temperature: 0.2,
        max_output_tokens: 128,
        timeout_ms: 5000,
        options: protocol.options(),
        transforms: vec![],
    };
    let catalog = PresetCatalog::single(GenerationPreset::new(ProviderTemplate::OpenAi(
        OpenAiTemplate::new(definition, None).unwrap(),
    )));
    assert_eq!(
        cartridge_runtime::active_preset(&catalog)
            .unwrap()
            .template()
            .model(),
        "fixture"
    );
}
