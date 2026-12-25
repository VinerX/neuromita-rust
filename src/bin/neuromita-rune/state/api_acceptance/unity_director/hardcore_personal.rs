use super::*;

fn receive(listener: &TcpListener, until: Instant) -> (std::net::TcpStream, String) {
    loop {
        match listener.accept() {
            Ok((mut socket, _)) => {
                let prompt = read_model_request(&mut socket);
                return (socket, prompt);
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(20))
            }
            Err(e) => panic!("missing HTTP request: {e}"),
        }
    }
}

fn respond(mut socket: std::net::TcpStream, text: &str) {
    let answer = json!({"segments":[{"text":text}]});
    let data = json!({"choices":[{"index":0,"message":{"role":"assistant",
        "content":answer.to_string()},"finish_reason":"stop"}]})
    .to_string();
    write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",data.len()).unwrap();
}

#[test]
#[ignore = "requires Unity HardcorePersonalRuneLoopback on the reported test port"]
fn rune_unity_hardcore_personal_isolation() {
    run(neuromita::character::CharacterId::Crazy);
}

#[test]
#[ignore = "requires Unity HardcoreOtherCharacterRuneLoopback on the reported test port"]
fn rune_unity_hardcore_other_character() {
    run(neuromita::character::CharacterId::Kind);
}

fn run(responder: neuromita::character::CharacterId) {
    let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
    let who = neuromita::character::CharacterId::Crazy;
    let (_profile, listener, mut rt, rx) = start_loopback(responder);
    rt.update(|s, _| s.navigate(Page::Sandbox));
    eprintln!("Personal fixture ready");
    let (game, prompt) = receive(&listener, Instant::now() + Duration::from_secs(240));
    assert!(prompt.contains("UnityFirstMarker"));
    wait_for(&mut rt, &rx, |s| {
        s.game_history_read_only() && s.games_ui.link_sessions == Some(1)
    });
    assert!(!rt.state.personal.active);
    let at = rt.state.chat.conversation().snapshot().unwrap().at;
    let loaded = |s: &State| s.personal.current().is_some_and(|(_, t)| !t.busy());
    tap(&mut rt, "sandbox-inspector-toggle");
    tap(&mut rt, "history-sandbox");
    wait_for(&mut rt, &rx, loaded);
    let input = format!("personal-input-{}", who.as_str());
    tap(&mut rt, &input);
    rt.paste("PersonalOnlyMarker".to_owned());
    rt.frame(0.016);
    rt.settle_all();
    rt.frame(0.016);
    tap(&mut rt, "personal-send");
    assert!(rt.state.personal.current().unwrap().1.sending());
    respond(game, "UnityFirstReply");
    let until = Instant::now() + Duration::from_secs(30);
    let mut second = None;
    for _ in 0..2 {
        let (socket, prompt) = receive(&listener, until);
        if prompt.contains("PersonalOnlyMarker") {
            assert!(!prompt.contains("UnityFirstMarker") && !prompt.contains("UnityFirstReply"));
            assert!(rt.find("history-hardcore").is_none());
            tap(&mut rt, "sandbox-inspector-toggle");
            tap(&mut rt, "history-hardcore");
            assert!(rt.state.game_history_read_only() && !rt.state.personal.active);
            respond(socket, "PersonalOnlyReply");
        } else {
            assert!(prompt.contains("UnitySecondMarker"));
            assert!(prompt.contains("UnityFirstReply"));
            assert!(!prompt.contains("PersonalOnlyReply"));
            assert!(second.replace(socket).is_none());
        }
    }
    respond(second.unwrap(), "UnitySecondReply");
    wait_for(&mut rt, &rx, |s| {
        s.chat.conversation().snapshot().is_some_and(|v| {
            v.messages
                .iter()
                .any(|m| m.content.contains("UnitySecondReply"))
        })
    });
    let unity = rt.state.chat.conversation().snapshot().unwrap();
    assert_eq!(unity.at.branch_id, at.branch_id);
    assert!(unity.read_only && unity.hardcore);
    assert_eq!(unity.character, who);
    for reply in unity
        .messages
        .iter()
        .filter(|m| m.content.contains("Reply"))
    {
        assert_eq!(reply.speaker.as_deref(), Some(responder.as_str()));
    }
    assert!(
        unity
            .messages
            .iter()
            .all(|m| !m.content.contains("PersonalOnly"))
    );
    for token in [
        "UnityFirstMarker",
        "UnityFirstReply",
        "UnitySecondMarker",
        "UnitySecondReply",
    ] {
        assert_eq!(
            unity
                .messages
                .iter()
                .filter(|m| m.content.contains(token))
                .count(),
            1,
            "{token}"
        );
    }
    let mut screenshots = Screenshots::new();
    screenshots.capture(&mut rt, "hardcore-after-personal");
    tap(&mut rt, "sandbox-inspector-toggle");
    tap(&mut rt, "history-sandbox");
    wait_for(&mut rt, &rx, loaded);
    let (_, thread) = rt.state.personal.current().unwrap();
    assert_eq!(thread.failure, None);
    let messages = &thread.history.as_ref().unwrap().messages;
    assert_eq!(messages.len(), 2);
    assert!(
        messages
            .iter()
            .any(|m| m.content.contains("PersonalOnlyMarker"))
    );
    assert!(
        messages
            .iter()
            .any(|m| m.content.contains("PersonalOnlyReply"))
    );
    screenshots.capture(&mut rt, "personal-after-hardcore");
    assert!(rt.find("history-hardcore").is_none());
    tap(&mut rt, "sandbox-inspector-toggle");
    tap(&mut rt, "history-hardcore");
    assert!(rt.state.game_history_read_only());
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}
