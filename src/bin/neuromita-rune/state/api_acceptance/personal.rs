use super::*;
use crate::desktop::api_state::Field;
use std::io::{BufRead, BufReader};

#[test]
fn personal_runtime_reply_while_viewing_unity_and_restart() {
    let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
    let profile =
        Profile(std::env::temp_dir().join(format!("rune-personal-{}", uuid::Uuid::new_v4())));
    std::fs::create_dir(&profile.0).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    listener.set_nonblocking(true).unwrap();
    let (mut rt, rx) = open(&profile);
    wait_for(&mut rt, &rx, |s| {
        s.selection.is_some() && s.chat.conversation().snapshot().is_some()
    });
    tap(&mut rt, "api-add");
    wait_for(&mut rt, &rx, |s| {
        s.api_ui.selected.is_some() && !s.api_ui.busy()
    });
    let preset = rt.state.api_ui.selected.unwrap();
    let who = rt.state.selection.unwrap().character;
    rt.update(|s, _| {
        s.api_ui.choose_template("ollama");
        s.api_ui.field_mut(Field::Endpoint).replace_text(&address);
        s.api_ui
            .field_mut(Field::Model)
            .replace_text("personal-fixture");
        s.api_ui.model_changed();
        s.api_ui.field_mut(Field::Retries).replace_text("0");
        s.api_ui.draft.stream = true;
        s.api_save();
    });
    wait_for(&mut rt, &rx, |s| !s.api_ui.busy());
    rt.update(|s, _| {
        s.dispatch(Command::ActivePreset(preset));
        s.dispatch(Command::AssignAllPresets(
            who,
            neuromita::settings::PresetSelection::Specific(preset),
        ));
        s.dispatch(Command::VoiceInLauncher(false));
        s.navigate(Page::Sandbox);
    });
    wait_for(&mut rt, &rx, |s| {
        s.chat
            .conversation()
            .snapshot()
            .is_some_and(|v| v.model.as_ref().is_ok_and(|m| m == "personal-fixture"))
            && s.settings
                .as_ref()
                .is_some_and(|v| !v.values.voice.in_launcher)
    });
    let mut game_client = super::unity_director::hardcore_outage::Client::connect(&rt);
    game_client.start();
    wait_for(&mut rt, &rx, |s| s.personal.viewing_hardcore());
    let game = rt.state.chat.conversation().snapshot().unwrap().at;
    let loaded = |s: &State| s.personal.current().is_some_and(|(_, t)| !t.busy());
    tap(&mut rt, "sandbox-inspector-toggle");
    tap(&mut rt, "history-sandbox");
    wait_for(&mut rt, &rx, loaded);
    let key = format!("personal-input-{}", who.as_str());
    tap(&mut rt, &key);
    rt.paste("private fixture request".to_owned());
    rt.frame(0.016);
    rt.settle_all();
    rt.frame(0.016);
    tap(&mut rt, "personal-send");
    assert!(rt.state.personal.current().unwrap().1.sending());
    assert!(rt.find("history-hardcore").is_none());
    tap(&mut rt, "sandbox-inspector-toggle");
    tap(&mut rt, "history-hardcore");
    assert!(!rt.state.personal.active);
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut socket = loop {
        match listener.accept() {
            Ok((socket, _)) => break socket,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10))
            }
            Err(e) => panic!("personal provider: {e}"),
        }
    };
    socket.set_nonblocking(false).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut reader = BufReader::new(&mut socket);
    let mut length = 0;
    loop {
        let mut line = String::new();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        if let Some(size) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = size.trim().parse().unwrap();
        }
    }
    let mut bytes = vec![0; length];
    reader.read_exact(&mut bytes).unwrap();
    assert!(
        String::from_utf8(bytes)
            .unwrap()
            .contains("private fixture request")
    );
    let frames = format!(
        "data: {}\r\n\r\ndata: {}\r\n\r\ndata: [DONE]\r\n\r\n",
        serde_json::json!({"choices":[{"index":0,"delta":{"content":"{\"segments\":[{\"text\":\"Личный ответ\"}]}"},"finish_reason":null}]}),
        serde_json::json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]})
    );
    write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",frames.len(),frames).unwrap();
    socket.flush().unwrap();
    wait_for(&mut rt, &rx, loaded);
    let verify = |s: &State| {
        let (_, t) = s.personal.current().unwrap();
        assert_eq!(t.failure, None);
        let history = t.history.as_ref().unwrap();
        assert!(
            history
                .messages
                .iter()
                .any(|m| m.content == "private fixture request")
        );
        assert!(
            history
                .messages
                .iter()
                .any(|m| m.content.contains("Личный ответ"))
        );
        assert!(t.editor.text.is_empty());
        let unity = s.chat.conversation().snapshot().unwrap();
        assert_eq!(unity.at, game);
        assert!(unity.messages.is_empty());
    };
    verify(&rt.state);
    drop(game_client);
    drop(rt);
    let (mut rt, rx) = open(&profile);
    rt.update(|s, _| s.navigate(Page::Sandbox));
    wait_for(&mut rt, &rx, |s| {
        s.selection.is_some() && s.chat.conversation().snapshot().is_some()
    });
    assert!(!rt.state.personal.active);
    if rt.state.personal.viewing_hardcore() {
        tap(&mut rt, "sandbox-inspector-toggle");
        tap(&mut rt, "history-sandbox");
        wait_for(&mut rt, &rx, loaded);
        verify(&rt.state);
    } else {
        wait_for(&mut rt, &rx, |s| {
            s.chat.conversation().snapshot().is_some_and(|v| {
                v.messages
                    .iter()
                    .any(|m| m.content.contains("Личный ответ"))
                    && v.messages
                        .iter()
                        .any(|m| m.content == "private fixture request")
            })
        });
        assert!(rt.find("chat-input").is_some());
    }
}
