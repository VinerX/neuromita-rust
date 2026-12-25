use super::*;
use neuromita::{
    generation::StructuredResponse,
    settings::{HistoryGenerationMode, HistoryGenerationSettings, HistoryQueryTail, SettingsApi},
};

const INTRO: &str = "Hello, let's meet.";
const TOPIC: &str = "quartz";
const FOLLOW_UP: &str = "А дальше?";
const SPOKEN: &str = "We met by the quartz fountain at Oriole731.";
const FACT: &str = "The player keeps quartz in the Kestrel924 box.";
const MEETING_MARK: &str = "Oriole731";
const MEMORY_MARK: &str = "Kestrel924";
const ARCHIVE: &str = "[RETRIEVED TIMELINE EVIDENCE]";
const ROOM: &str = "Observatory548";
const LORE: &str = "Cappie is a rock fan";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Unmet,
    Dialogue,
    Archive,
    OutsideWindow,
}

fn search(mode: HistoryGenerationMode, limit_without_retrieval: bool) {
    SettingsApi::edit::<HistoryGenerationSettings>(|s| {
        s.mode = mode;
        s.active_messages = 1;
        s.limit_without_retrieval = limit_without_retrieval;
        s.continuity.enabled = true;
        s.query_tail = Some(HistoryQueryTail {
            messages: 0,
            ..Default::default()
        });
    })
    .unwrap();
}

fn sandbox(message: &str) -> Value {
    json!({
        "action":"create_task", "req_id":uid(), "type":"answer", "character":"Kind",
        "sender":"Player", "participants":["Kind"], "data":{"message":message},
        "context":{"world_state":ROOM}
    })
}

fn actor_turn(actor: &Value, message: &str) -> Value {
    let mut request = player(actor, 0, message);
    request["context"]["exact_gameplay_context"] = json!(ROOM);
    request
}

fn in_section(part: &str, section: &str, text: &str) -> bool {
    part.split_once(&format!("[{section}]"))
        .and_then(|(_, rest)| rest.split_once(&format!("[/{section}]")))
        .is_some_and(|(body, _)| body.contains(text))
}

fn check_body(stage: &str, body: &Value, source: Source) {
    let system = body["systemInstruction"].to_string();
    let wire = body.to_string();
    let contents = body["contents"].as_array().unwrap();
    let unmet = source == Source::Unmet;
    assert!(system.contains(LORE), "{stage}: missing Kind backstory");
    for marker in [MEETING_MARK, MEMORY_MARK, ROOM, "[First Encounter]"] {
        assert!(
            !system.contains(marker),
            "{stage}: systemInstruction: {marker}"
        );
    }
    assert_eq!(
        wire.matches("[First Encounter]").count(),
        usize::from(unmet),
        "{stage}"
    );
    assert_eq!(
        wire.contains("Do not invent previous meetings"),
        unmet,
        "{stage}"
    );
    assert!(
        wire.contains("[Current State]") && wire.contains(ROOM),
        "{stage}"
    );
    let archive = source == Source::Archive;
    assert_eq!(
        wire.contains(ARCHIVE),
        archive,
        "{stage}: timeline retrieval"
    );
    for (marker, present) in [
        (MEETING_MARK, archive || source == Source::Dialogue),
        (MEMORY_MARK, !unmet),
    ] {
        let count = usize::from(present);
        let hits: Vec<_> = contents
            .iter()
            .filter(|item| item["parts"].to_string().contains(marker))
            .collect();
        assert_eq!(hits.len(), count, "{stage}: {marker} in contents: {hits:?}");
        assert_eq!(wire.matches(marker).count(), count, "{stage}: {marker}");
        if let Some(item) = hits.first() {
            assert_eq!(item["role"], "model", "{stage}: {marker}");
            let part = item["parts"][0]["text"].as_str().unwrap();
            if marker == MEETING_MARK {
                assert!(part.contains(SPOKEN), "{stage}: {part}");
                assert_eq!(
                    in_section(part, "RETRIEVED TIMELINE EVIDENCE", SPOKEN),
                    archive,
                    "{stage}: {part}"
                );
            } else {
                assert!(part.contains(FACT), "{stage}: {part}");
                assert!(
                    in_section(part, "LONG-TERM MEMORY", FACT)
                        || in_section(part, "ACTIVE MEMORY", FACT),
                    "{stage}: {part}"
                );
            }
        }
    }
}

async fn check_turn(game: &mut Game, stage: &str, request: Value, source: Source) {
    let (task, call) = game.begin(&request).await;
    let input = &call.context;
    assert_eq!(
        input.view.branch,
        game.app.timeline_selection().branch_id,
        "{stage}"
    );
    if let Some(scope) = request["context"]["hardcore_actor_memory"].as_object() {
        let diagnostic = game
            .app
            .presenter()
            .chat
            .latest_diagnostic_view(input.character_id)
            .unwrap()
            .context
            .unwrap();
        assert_eq!(diagnostic.owner, Some(input.actor_key()), "{stage}");
        let actor = diagnostic.hardcore.unwrap().actor_instance_id;
        assert_eq!(actor.text, scope["actor_instance_id"], "{stage}");
    }
    let prompt = input.prompt.as_ref().expect("bundled Kind prompt");
    assert!(
        prompt.stable.iter().any(|part| part.contains(LORE)),
        "{stage}"
    );
    let runtime = input.runtime_context.as_ref().unwrap().render();
    assert!(runtime.contains(ROOM), "{stage}");
    for marker in [MEETING_MARK, MEMORY_MARK] {
        for part in prompt.stable.iter().chain(prompt.dynamic.iter()) {
            assert!(!part.contains(marker), "{stage}: template: {marker}");
        }
        assert!(
            !runtime.contains(marker),
            "{stage}: Unity context: {marker}"
        );
        assert!(
            !input.current_input.contains(marker),
            "{stage}: input: {marker}"
        );
    }
    let known = source != Source::Unmet;
    let messages = input.view.messages();
    if !known {
        assert_eq!(messages.len(), 1, "{stage}: unexpected prior dialogue");
    }
    let past = messages.iter().find(|m| m.content.contains(MEETING_MARK));
    assert_eq!(past.is_some(), known, "{stage}: dialogue");
    assert!(
        !messages.iter().any(|m| m.content.contains(MEMORY_MARK)),
        "{stage}"
    );
    assert_eq!(
        input
            .memories
            .iter()
            .any(|m| m.content.contains(MEMORY_MARK)),
        known,
        "{stage}: memory_add"
    );
    let evidence = input.prepared_knowledge.as_deref().unwrap_or_default();
    assert_eq!(
        evidence.contains(MEETING_MARK),
        source == Source::Archive,
        "{stage}: {evidence}"
    );
    if source == Source::Archive {
        let id = past.unwrap().event_id;
        assert!(
            input.history_window.as_ref().unwrap().is_archived(id),
            "{stage}"
        );
        let line = format!("event={} text={}", id.0, json!(SPOKEN));
        assert!(evidence.lines().any(|s| s == line), "{stage}: {evidence}");
    }
    let body = crate::local_gemini_payload(call.context).await;
    check_body(stage, &body, source);

    let response = if request["data"]["message"] == INTRO {
        let mut answer = StructuredResponse::spoken(SPOKEN.to_owned());
        answer.memory_add = Some(vec![format!("normal|{FACT}")]);
        answer
    } else {
        StructuredResponse::spoken("OK".to_owned())
    };
    call.reply.structured(response);
    let reply = receive_unity(&mut game.read, "task_update", true).await;
    assert_eq!(reply["uid"], task);
    assert_eq!(reply["status"], "SUCCESS", "{stage}: {reply}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn five_requests_keep_the_meeting_with_its_kind_instance_and_branch() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start_with_catalog(true).await;
    let before = game.ready().await;
    let (owner, sibling) = game.pair().await;
    search(HistoryGenerationMode::Keyword, false);

    check_turn(&mut game, "new", actor_turn(&owner, INTRO), Source::Unmet).await;
    check_turn(
        &mut game,
        "repeat",
        actor_turn(&owner, TOPIC),
        Source::Archive,
    )
    .await;
    check_turn(
        &mut game,
        "sibling",
        actor_turn(&sibling, TOPIC),
        Source::Unmet,
    )
    .await;

    game.transition(json!({
        "kind":"select_branch", "operation_id":uid(),
        "expected_branch_id":owner["expected_branch_id"], "snapshot":snapshot("CappieHouse","c"),
        "target_branch_id":before["active_branch_id"],
        "expected_target_session_id":before["active_session_id"]
    }))
    .await;
    check_turn(&mut game, "before", sandbox(TOPIC), Source::Unmet).await;
    game.transition(json!({
        "kind":"resume", "operation_id":uid(),
        "expected_branch_id":before["active_branch_id"], "snapshot":snapshot("KindHouse","d"),
        "target_branch_id":owner["expected_branch_id"], "expected_target_session_id":owner["session_id"]
    }))
    .await;
    check_turn(
        &mut game,
        "reopened",
        actor_turn(&owner, TOPIC),
        Source::Archive,
    )
    .await;
    game.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn search_off_keeps_only_the_selected_sandbox_history_across_a_fork() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start_with_catalog(true).await;
    search(HistoryGenerationMode::Off, false);
    let root = game.ready().await;
    let before = game.transition(json!({
        "kind":"checkpoint", "operation_id":uid(), "expected_branch_id":root["active_branch_id"],
        "snapshot":snapshot("KindHouse","a")
    })).await;
    check_turn(&mut game, "new", sandbox(INTRO), Source::Unmet).await;
    check_turn(&mut game, "history", sandbox(TOPIC), Source::Dialogue).await;
    let fork = game
        .transition(json!({
            "kind":"fork", "operation_id":uid(), "expected_branch_id":root["active_branch_id"],
            "checkpoint_id":before["target"]["checkpoint_id"], "snapshot":snapshot("KindHouse","b")
        }))
        .await;
    assert_eq!(fork["target_session_id"], root["active_session_id"]);
    assert_ne!(fork["target_branch_id"], root["active_branch_id"]);
    check_turn(&mut game, "fork", sandbox(TOPIC), Source::Unmet).await;
    game.transition(json!({
        "kind":"select_branch", "operation_id":uid(), "expected_branch_id":fork["target_branch_id"],
        "target_branch_id":root["active_branch_id"], "expected_target_session_id":root["active_session_id"],
        "snapshot":snapshot("KindHouse","c")
    }))
    .await;
    check_turn(&mut game, "parent", sandbox(TOPIC), Source::Dialogue).await;
    game.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn follow_up_cannot_borrow_a_topic_or_bypass_disabled_search() {
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start_with_catalog(true).await;
    let (sibling, owner) = game.pair().await;
    search(HistoryGenerationMode::Keyword, false);
    for (stage, actor, text, source) in [
        ("new", &owner, INTRO, Source::Unmet),
        ("topic", &owner, TOPIC, Source::Archive),
        ("sibling", &sibling, FOLLOW_UP, Source::Unmet),
        ("continue", &owner, FOLLOW_UP, Source::Archive),
    ] {
        check_turn(&mut game, stage, actor_turn(actor, text), source).await;
    }
    search(HistoryGenerationMode::Off, true);
    check_turn(
        &mut game,
        "off",
        actor_turn(&owner, FOLLOW_UP),
        Source::OutsideWindow,
    )
    .await;
    game.stop().await;
}
