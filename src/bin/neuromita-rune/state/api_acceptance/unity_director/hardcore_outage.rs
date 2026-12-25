use super::*;
use crate::desktop_common::contracts::GenerationIssue;
use std::net::TcpStream;

fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}

pub(in super::super) struct Client(BufReader<TcpStream>);

impl Client {
    pub(in super::super) fn connect(rt: &Runtime<State>) -> Self {
        let addr = rt
            .state
            .runtime
            .as_ref()
            .unwrap()
            .game_link_address
            .get()
            .unwrap();
        let socket = TcpStream::connect(addr).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        let mut client = Self(BufReader::new(socket));
        client.send(json!({"action":"hello","client_role":"game"}));
        client.receive("hello_ack");
        client
    }

    fn send(&mut self, frame: Value) {
        writeln!(self.0.get_mut(), "{frame}").unwrap();
    }

    fn receive(&mut self, kind: &str) -> Value {
        loop {
            let mut line = String::new();
            assert!(self.0.read_line(&mut line).unwrap() > 0);
            let frame: Value = serde_json::from_str(&line).unwrap();
            assert_ne!(frame["type"], "error", "{frame}");
            if frame["type"] == kind && frame["status"] != "PENDING" {
                return frame;
            }
        }
    }

    fn command(&mut self, name: &str, mut fields: Value) -> Value {
        fields["action"] = json!("timeline");
        fields["protocol_version"] = json!(1);
        fields["req_id"] = json!(id());
        fields["command"] = json!(name);
        self.send(fields);
        let result = self.receive("timeline_result");
        assert_eq!(result["ok"], true, "{name} {result}");
        result["body"].clone()
    }

    pub(in super::super) fn start(&mut self) -> Value {
        let root = self.command("hardcore_readiness", json!({}));
        let snapshot = || json!({"snapshot_id":id(),"version":1,"sha256":uuid::Uuid::new_v4().simple().to_string().repeat(2),"scene":"KindHouse"});
        let op = id();
        let target = self.command("prepare", json!({
                "kind":"hardcore_new", "operation_id":op, "expected_branch_id":root["active_branch_id"],
                "snapshot":snapshot(), "initial_world":snapshot()
            }));
        for cmd in ["commit", "ack"] {
            self.command(cmd, json!({"operation_id":op}));
        }
        let actor = id();
        self.command("hardcore_actor_bind", json!({"session_id":target["target_session_id"],
                "expected_branch_id":target["target_branch_id"], "actor_id":actor, "template_id":"Kind"}));
        json!({"session_id":target["target_session_id"],"branch_id":target["target_branch_id"],
                "actor_instance_id":actor,"character_id":"Kind","epoch":0})
    }

    fn turn(&mut self, owner: &Value, message: &str) {
        let actor = &owner["actor_instance_id"];
        self.send(
            json!({"action":"create_task","req_id":id(),"type":"answer","character":owner["character_id"],
                "sender":"Player","participants":[],"data":{"message":message},
                "context":{"exact_gameplay_context":"synthetic room","hardcore_actor_memory":owner,
                    "dialogue":{"speaker_actor_id":"Player","responder_actor_id":actor,
                        "participants":[{"actor_id":actor,"character_id":owner["character_id"]}]}}}),
        );
    }
}

fn respond(listener: &TcpListener, marker: &str, success: bool) {
    reply(listener, marker, success, "RecoveryConfirmed")
}

fn reply(listener: &TcpListener, marker: &str, success: bool, text: &str) {
    reply_for(listener, marker, success, text, "director-fixture")
}

fn reply_for(listener: &TcpListener, marker: &str, success: bool, text: &str, model: &str) {
    let until = Instant::now() + Duration::from_secs(15);
    let mut socket = loop {
        match listener.accept() {
            Ok((s, _)) => break s,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(10))
            }
            Err(e) => panic!("missing request {marker}: {e}"),
        }
    };
    let prompt = read_model_request_for(&mut socket, model);
    if marker == "RetryOnceProbe" {
        assert_eq!(prompt.matches(marker).count(), 1, "duplicated player input");
    }
    assert!(
        prompt.contains(marker),
        "unexpected generation before {marker}"
    );
    let (status, data) = if success {
        let answer = json!({"segments":[{"text":text}]});
        (
            "200 OK",
            json!({"choices":[{"index":0,"message":{"role":"assistant",
                "content":answer.to_string()},"finish_reason":"stop"}]})
            .to_string(),
        )
    } else {
        ("503 Service Unavailable", "{}".to_owned())
    };
    write!(socket, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}", data.len()).unwrap();
}

#[test]
fn hardcore_retry_exhaustion_shows_http_issue_and_reopens_same_branch() {
    let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
    let (profile, listener, mut rt, rx) =
        start_with_retries(neuromita::character::CharacterId::Kind, 2);
    rt.update_if(|s, _| {
        s.navigate(Page::Sandbox);
        true
    });
    let mut game = Client::connect(&rt);
    let owner = game.start();
    game.turn(&owner, "OutageProbe");
    for _ in 0..3 {
        respond(&listener, "OutageProbe", false);
    }
    let failure = game.receive("task_update");
    assert_eq!(failure["status"], "FAILED_ON_GENERATION", "{failure}");
    assert_eq!(failure["body"]["result"]["hardcore_provider_failure"], true);
    wait_for(&mut rt, &rx, |s| s.generation_error.is_some());
    let event = rt.state.generation_error.unwrap();
    assert_eq!(event.issue, Some(GenerationIssue::Http(503)));
    assert_eq!(event.character, neuromita::character::CharacterId::Kind);
    rt.frame(0.016);
    rt.settle_all();
    rt.frame(0.016);
    assert!(rt.find("game-generation-status").is_some());
    assert!(rt.find("game-generation-retry").is_none());
    assert!(rt.elements().iter().any(|e| !e.exiting
        && e.text.as_deref().is_some_and(
            |t| t.contains("HTTP 503") && (t.contains("Продолжить") || t.contains("Continue"))
        )));
    Screenshots::new().capture(&mut rt, "hardcore-http-503");
    drop(game);
    drop(rt);
    drop(rx);

    let (mut rt, rx) = open_with_capture(&profile, None);
    let mut game = Client::connect(&rt);
    let ready = game.command("hardcore_readiness", json!({}));
    assert_eq!(ready["active_branch_id"], owner["branch_id"]);
    assert_eq!(ready["active_session_id"], owner["session_id"]);
    game.turn(&owner, "RecoveryProbe");
    respond(&listener, "RecoveryProbe", true);
    let result = game.receive("task_update");
    assert_eq!(result["status"], "SUCCESS", "{result}");
    assert_eq!(result["body"]["data"]["hardcore_actor_memory"], owner);
    assert!(
        result["body"]["result"]
            .to_string()
            .contains("RecoveryConfirmed")
    );
    drop(game);
    wait_for(&mut rt, &rx, |s| s.games_ui.link_sessions == Some(0));
    assert!(rt.state.generation_error.is_none());
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn hardcore_retry_uses_the_reassigned_preset_without_replaying_player_input() {
    let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
    let kind = neuromita::character::CharacterId::Kind;
    let (_profile, first, mut rt, rx) = start_with_retries(kind, 2);
    let mut game = Client::connect(&rt);
    let owner = game.start();
    game.turn(&owner, "RetryOnceProbe");
    for _ in 0..3 {
        respond(&first, "RetryOnceProbe", false);
    }
    let failure = game.receive("task_update");
    assert_eq!(failure["status"], "FAILED_ON_GENERATION");
    assert_eq!(failure["body"]["result"]["hardcore_retry_available"], true);
    let replacement = assign_loopback(&mut rt, &rx, kind, 1, "replacement-fixture");
    let request = &failure["body"]["data"]["req_id"];
    game.send(
        json!({"action":"retry_hardcore","failed":failure["uid"],"req_id":request,
        "hardcore_actor_memory":owner}),
    );
    reply_for(
        &replacement,
        "RetryOnceProbe",
        true,
        "RecoveryConfirmed",
        "replacement-fixture",
    );
    let answer = game.receive("task_update");
    assert_eq!(answer["status"], "SUCCESS", "{answer}");
    assert_eq!(answer["body"]["data"]["hardcore_retry_of"], failure["uid"]);
    assert_eq!(answer["body"]["data"]["hardcore_actor_memory"], owner);
    assert_eq!(&answer["body"]["data"]["req_id"], request);
    for listener in [first, replacement] {
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}

#[test]
fn hardcore_retry_keeps_one_input_and_only_accepts_the_exact_failed_attempt() {
    let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
    let (_profile, listener, rt, _rx) =
        start_with_retries(neuromita::character::CharacterId::Kind, 2);
    let mut game = Client::connect(&rt);
    let owner = game.start();
    game.turn(&owner, "RetryOnceProbe");
    for _ in 0..3 {
        respond(&listener, "RetryOnceProbe", false);
    }
    let failure = game.receive("task_update");
    assert_eq!(
        failure["body"]["result"]["hardcore_retry_available"], true,
        "{failure}"
    );
    let request = &failure["body"]["data"]["req_id"];
    let retry = json!({"action":"retry_hardcore","failed":failure["uid"],"req_id":request,
        "hardcore_actor_memory":owner});
    let mut wrong = retry.clone();
    wrong["hardcore_actor_memory"]["actor_instance_id"] = json!(id());
    game.send(wrong);
    assert_eq!(
        game.receive("hardcore_retry_rejected")["failed"],
        failure["uid"]
    );
    game.send(retry.clone());
    game.send(retry.clone());
    assert_eq!(
        game.receive("hardcore_retry_rejected")["failed"],
        failure["uid"]
    );
    respond(&listener, "RetryOnceProbe", true);
    let answer = game.receive("task_update");
    assert_eq!(answer["status"], "SUCCESS", "{answer}");
    assert_ne!(answer["uid"], failure["uid"]);
    assert_eq!(answer["body"]["data"]["hardcore_retry_of"], failure["uid"]);
    assert_eq!(answer["body"]["data"]["hardcore_actor_memory"], owner);
    assert_eq!(&answer["body"]["data"]["req_id"], request);
    game.send(retry);
    assert_eq!(
        game.receive("hardcore_retry_rejected")["failed"],
        failure["uid"]
    );
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn archive_copy_removal_keeps_game_history_and_other_requests() {
    use neuromita::character::CharacterId;
    let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
    let (profile, listener, mut rt, rx) = start_with_retries(CharacterId::Kind, 1);
    wait_for(&mut rt, &rx, |s| s.standard_editable());
    rt.update(|s, _| {
        s.save_standard(
            neuromita::presentation::StandardSettingsEdit::RequestArchive(
                neuromita::settings::RequestArchiveSettings {
                    enabled: true,
                    ..Default::default()
                },
            ),
        )
    });
    wait_for(&mut rt, &rx, |s| {
        s.settings.as_ref().is_some_and(|v| {
            v.values.request_archive.enabled && v.persisted_revision == Some(v.revision)
        })
    });
    let mut game = Client::connect(&rt);
    let kind = game.start();
    rt.update_if(|s, _| {
        s.navigate(Page::Sandbox);
        true
    });
    wait_for(&mut rt, &rx, |s| {
        s.chat
            .conversation()
            .snapshot()
            .is_some_and(|snap| snap.hardcore && snap.read_only)
    });
    let mut copies = Vec::new();
    for (input, answer) in [
        ("FirstQuestion", "FirstAnswer"),
        ("SecondQuestion", "SecondAnswer"),
    ] {
        game.turn(&kind, input);
        reply(&listener, input, true, answer);
        let result = game.receive("task_update");
        assert_eq!(result["status"], "SUCCESS");
        wait_for(&mut rt, &rx, |s| {
            s.chat
                .conversation()
                .snapshot()
                .is_some_and(|snap| snap.messages.iter().any(|m| m.content.as_str() == answer))
        });
        let request = rt
            .state
            .chat
            .conversation()
            .snapshot()
            .unwrap()
            .messages
            .iter()
            .find(|m| m.content.as_str() == answer)
            .unwrap()
            .diagnostic_request()
            .unwrap();
        let path = profile
            .0
            .join("RequestContexts")
            .join(format!("{request}.json"));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
        while !path.is_file() {
            assert!(std::time::Instant::now() < deadline, "archive not written");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        copies.push(path);
    }
    let previous = std::fs::read(&copies[0]).unwrap();
    let anchor = rt.state.chat.conversation().snapshot().unwrap().at;
    rt.update(|s, _| s.sandbox_diagnostics());
    wait_for(&mut rt, &rx, |s| s.sandbox_ui.diagnostics.ready());
    tap(&mut rt, "diagnostic-remove");
    tap(&mut rt, "diagnostic-remove-cancel");
    assert!(copies[1].is_file());
    tap(&mut rt, "diagnostic-remove");
    tap(&mut rt, "diagnostic-remove-confirm");
    wait_for(&mut rt, &rx, |s| s.sandbox_ui.diagnostics.copy_removed());
    assert!(!copies[1].exists());
    assert_eq!(previous, std::fs::read(&copies[0]).unwrap());
    let snap = rt.state.chat.conversation().snapshot().unwrap();
    assert_eq!(anchor, snap.at);
    assert!(
        snap.messages
            .iter()
            .any(|m| m.content.as_str() == "SecondAnswer")
    );
}

#[test]
fn hardcore_history_follows_both_actors_without_redirecting_game_turns() {
    use neuromita::character::CharacterId;
    let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
    let (profile, listener, mut rt, rx) = start_with_retries(CharacterId::Kind, 1);
    let mut game = Client::connect(&rt);
    let kind = game.start();
    let mut crazy = kind.clone();
    crazy["actor_instance_id"] = json!(id());
    crazy["character_id"] = json!("Crazy");
    game.command("hardcore_actor_bind", json!({"session_id":crazy["session_id"],
        "expected_branch_id":crazy["branch_id"],"actor_id":crazy["actor_instance_id"], "template_id":"Crazy"}));
    rt.update_if(|s, _| {
        s.navigate(Page::Sandbox);
        true
    });
    wait_for(&mut rt, &rx, |s| {
        s.chat
            .conversation()
            .snapshot()
            .is_some_and(|v| v.hardcore && v.read_only)
    });
    assert!(rt.state.all_mitas_history());
    assert!(rt.find("chat-input").is_none());
    assert!(rt.find("history-sandbox").is_none());
    tap(&mut rt, "sandbox-inspector-toggle");
    assert!(rt.find("history-sandbox").is_some());
    let mut shots = Screenshots::new();
    shots.capture(&mut rt, "hardcore-session-picker");
    tap(&mut rt, "sandbox-inspector-close");
    let mut turn = |actor: &Value, question: &str, answer: &str| {
        game.turn(actor, question);
        reply(&listener, question, true, answer);
        let result = game.receive("task_update");
        assert_eq!(result["status"], "SUCCESS", "{result}");
        assert_eq!(&result["body"]["data"]["hardcore_actor_memory"], actor);
    };
    turn(&kind, "KindQuestion", "KindAnswer");
    turn(&crazy, "CrazyQuestion", "CrazyAnswer");
    let has = |s: &State, text: &str| {
        s.chat
            .conversation()
            .snapshot()
            .is_some_and(|v| v.messages.iter().any(|m| m.content.as_str() == text))
    };
    wait_for(&mut rt, &rx, |s| has(s, "CrazyAnswer"));
    let visible = |rt: &Runtime<State>, text: &str| {
        rt.elements()
            .iter()
            .any(|e| !e.exiting && e.text.as_deref().is_some_and(|t| t.contains(text)))
    };
    assert!(visible(&rt, "KindAnswer") && visible(&rt, "CrazyAnswer"));
    let check_context = |rt: &mut Runtime<State>, expected: CharacterId, text: &str| {
        let id = rt
            .state
            .chat
            .conversation()
            .snapshot()
            .unwrap()
            .messages
            .iter()
            .find(|m| m.content.as_str() == text)
            .unwrap()
            .diagnostic_request()
            .unwrap();
        rt.update(|s, _| s.sandbox_diagnostics());
        wait_for(rt, &rx, |s| s.sandbox_ui.diagnostics.ready());
        let view = rt
            .state
            .sandbox_ui
            .diagnostics
            .view()
            .expect("visible reply context");
        assert_eq!((view.request.character, view.request.id), (expected, id.0));
        rt.key(rune::KeyEvent {
            key: rune::Key::Escape,
            mods: Default::default(),
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert!(!rt.state.sandbox_ui.diagnostics.open);
    };
    check_context(&mut rt, CharacterId::Crazy, "CrazyAnswer");
    shots.capture(&mut rt, "hardcore-both-actors");
    tap(&mut rt, "sandbox-character-trigger");
    tap(&mut rt, "sandbox-character-choice-item-Kind");
    wait_for(&mut rt, &rx, |s| {
        !s.all_mitas_history()
            && s.selection
                .is_some_and(|sel| sel.character == CharacterId::Kind)
    });
    turn(&crazy, "AnotherQuestion", "AnotherAnswer");
    wait_for(&mut rt, &rx, |s| has(s, "AnotherAnswer"));
    assert!(visible(&rt, "KindAnswer"));
    assert!(!visible(&rt, "AnotherAnswer") && !visible(&rt, "CrazyAnswer"));
    assert!(rt.find("chat-input").is_none());
    assert!(!visible(&rt, "CrazyQuestion") && !visible(&rt, "AnotherQuestion"));
    check_context(&mut rt, CharacterId::Kind, "KindAnswer");
    shots.capture(&mut rt, "hardcore-kind-only");
    wait_for(&mut rt, &rx, |s| {
        s.settings
            .as_ref()
            .is_some_and(|v| !v.values.interface.chat_presentation.hardcore_all_characters)
    });
    drop(game);
    drop(rt);
    drop(rx);
    let (mut rt, rx) = open_with_capture(&profile, None);
    rt.update_if(|s, _| {
        s.navigate(Page::Sandbox);
        true
    });
    wait_for(&mut rt, &rx, |s| {
        s.settings.is_some()
            && has(s, "AnotherAnswer")
            && s.sandbox_connected()
            && s.selection
                .is_some_and(|v| v.character == CharacterId::Kind)
    });
    assert!(!rt.state.all_mitas_history());
    assert!(visible(&rt, "KindAnswer") && !visible(&rt, "CrazyAnswer"));
    assert!(rt.find("chat-input").is_none());
    tap(&mut rt, "sandbox-character-trigger");
    tap(&mut rt, "sandbox-all-mitas");
    assert!(rt.state.all_mitas_history());
    assert!(visible(&rt, "AnotherAnswer"));
}
