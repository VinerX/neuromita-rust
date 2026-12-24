//! Pair this explicit test with the Unity Play Mode GameMaster socket test.
//! Only the model is simulated. Rune, the HTTP provider and GameLink use real transports.
use super::*;
use crate::desktop::{api_state::Field, settings_state::Tab};
use neuromita::settings::{PresetSelection, SettingsArea};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader};

#[test]
#[ignore = "requires an isolated Unity Play Mode client"]
fn rune_unity_director_loopback() {
    let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
    let (_profile, listener, mut rt, rx) =
        start_loopback(neuromita::character::CharacterId::GameMaster);
    rt.update_if(|s, _| {
        s.select_settings_tab(Tab::Section(SettingsArea::Games));
        true
    });
    for key in ["settings-section-game-dialogues", "game-master"] {
        rt.update_if(move |_, tx| {
            tx.scroll_into_view(key);
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        tap(&mut rt, key);
    }
    wait_for(&mut rt, &rx, |s| {
        s.standard_editable()
            && s.settings.as_ref().is_some_and(|v| {
                v.values.dialogue.game_master_enabled && v.persisted_revision == Some(v.revision)
            })
    });
    assert_eq!(
        rt.state
            .settings
            .as_ref()
            .unwrap()
            .values
            .dialogue
            .game_master_repeat,
        2
    );
    eprintln!("Director fixture ready");
    let mut deadline = Instant::now() + Duration::from_secs(180);
    let mut calls = 0;
    while Instant::now() < deadline {
        while let Ok(update) = rx.try_recv() {
            if update.rune_route().is_some() {
                rt.update_if(|s, tx| s.apply_rendered(update, tx));
            }
        }
        let mut socket = match listener.accept() {
            Ok((socket, _)) => socket,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            Err(e) => panic!("model listener: {e}"),
        };
        calls += 1;
        assert_eq!(calls, 1, "reconnect caused another provider request");
        let prompt = read_model_request(&mut socket);
        assert!(prompt.contains("DirectorVisibleMarker"));
        assert!(!prompt.contains("DirectorPrivateMarker"));
        let answer = json!({"segments":[{"text":"private","intents":[
            {"type":"dialogue.send_system_message","payload":{"character":"Kind","message":"DirectMarker"}},
            {"type":"dialogue.broadcast_system_message","payload":{"message":"BroadcastMarker"}}
        ]}]});
        let data=json!({"choices":[{"index":0,"message":{"role":"assistant","content":answer.to_string()},"finish_reason":"stop"}]}).to_string();
        std::thread::sleep(Duration::from_millis(500));
        write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",data.len(),data).unwrap();
        socket.flush().unwrap();
        deadline = Instant::now() + Duration::from_secs(15);
    }
    assert_eq!(calls, 1);
}

fn start_loopback(
    character: neuromita::character::CharacterId,
) -> (Profile, TcpListener, Runtime<State>, mpsc::Receiver<Update>) {
    start_with_retries(character, 0)
}

fn start_with_retries(
    character: neuromita::character::CharacterId,
    retries: u8,
) -> (Profile, TcpListener, Runtime<State>, mpsc::Receiver<Update>) {
    let profile =
        Profile(std::env::temp_dir().join(format!("rune-director-{}", uuid::Uuid::new_v4())));
    std::fs::create_dir(&profile.0).unwrap();
    let (mut rt, rx) = open_with_capture(&profile, None);
    wait_for(&mut rt, &rx, |s| {
        s.selection.is_some() && s.chat.conversation().snapshot().is_some()
    });
    let listener = assign_loopback(&mut rt, &rx, character, retries, "director-fixture");
    (profile, listener, rt, rx)
}

fn assign_loopback(
    rt: &mut Runtime<State>,
    rx: &mpsc::Receiver<Update>,
    character: neuromita::character::CharacterId,
    retries: u8,
    model: &'static str,
) -> TcpListener {
    let previous = rt.state.api_ui.selected;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap().to_string();
    tap(rt, "api-add");
    wait_for(rt, rx, |s| {
        s.api_ui.selected.is_some() && s.api_ui.selected != previous && !s.api_ui.busy()
    });
    let preset = rt.state.api_ui.selected.unwrap();
    rt.update_if(|s, _| {
        s.api_ui.choose_template("ollama");
        s.api_ui.field_mut(Field::Endpoint).replace_text(&address);
        s.api_ui.field_mut(Field::Model).replace_text(model);
        s.api_ui.model_changed();
        s.api_ui
            .field_mut(Field::Retries)
            .replace_text(&retries.to_string());
        s.api_ui.draft.stream = false;
        s.api_save();
        true
    });
    wait_for(rt, rx, |s| !s.api_ui.busy());
    assert!(
        rt.state
            .api_ui
            .record()
            .is_some_and(|r| r.configured && !r.stream)
    );
    rt.update_if(|s, _| {
        s.dispatch(Command::ActivePreset(preset));
        s.dispatch(Command::AssignAllPresets(
            character,
            PresetSelection::Specific(preset),
        ));
        s.dispatch(Command::VoiceInLauncher(false));
        true
    });
    wait_for(rt, rx, |s| {
        s.chat
            .conversation()
            .snapshot()
            .is_some_and(|v| v.model.as_ref().is_ok_and(|m| m == model))
            && s.settings
                .as_ref()
                .is_some_and(|v| !v.values.voice.in_launcher)
    });
    listener
}

fn read_model_request(socket: &mut std::net::TcpStream) -> String {
    read_model_request_for(socket, "director-fixture")
}

fn read_model_request_for(mut socket: &mut std::net::TcpStream, expected_model: &str) -> String {
    socket.set_nonblocking(false).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut reader = BufReader::new(&mut socket);
    let mut len = 0;
    loop {
        let mut line = String::new();
        assert!(reader.read_line(&mut line).unwrap() > 0);
        if line == "\r\n" {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            len = value.trim().parse::<usize>().unwrap();
        }
    }
    assert!((1..=4_194_304).contains(&len));
    let mut body = vec![0; len];
    reader.read_exact(&mut body).unwrap();
    let request: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(request["model"], expected_model);
    let prompt = request["messages"].to_string();
    prompt
}

#[test]
#[ignore = "requires Unity SandboxRetryRuneLoopback in isolated Play Mode"]
fn rune_unity_retry_loopback() {
    run_retry_loopback(false);
}

#[test]
#[ignore = "requires Unity SandboxRetryAfterReconnect in isolated Play Mode"]
fn rune_unity_reconnect_loopback() {
    run_retry_loopback(true);
}

fn run_retry_loopback(reconnect: bool) {
    let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
    let (_profile, listener, mut rt, rx) = start_loopback(neuromita::character::CharacterId::Kind);
    rt.update_if(|s, _| {
        s.navigate(Page::Sandbox);
        true
    });
    eprintln!("Retry fixture ready");
    let deadline = Instant::now() + Duration::from_secs(180);
    let mut calls = 0;
    let mut clicked = false;
    while Instant::now() < deadline {
        while let Ok(update) = rx.try_recv() {
            if update.rune_route().is_some() {
                rt.update_if(|s, tx| s.apply_rendered(update, tx));
            }
        }
        if !reconnect && calls > 0 && calls < 2 && rt.state.games_ui.link_sessions == Some(0) {
            panic!(
                "Unity disconnected before retry, clicked={clicked}, error={:?}",
                rt.state.error
            );
        }
        if calls == 1
            && !clicked
            && rt.state.generation_error.is_some()
            && rt
                .state
                .unity_retry
                .is_some_and(|binding| (binding.origin != binding.recipient) == reconnect)
        {
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            assert!(rt.find("game-generation-retry").is_some());
            Screenshots::new().capture(&mut rt, "unity-retry");
            tap(&mut rt, "game-generation-retry");
            assert!(rt.state.unity_retry.is_none(), "retry was not dispatched");
            clicked = true;
        }
        if calls == 2
            && rt.state.generation_error.is_none()
            && rt.state.games_ui.link_sessions == Some(0)
        {
            assert!(rt.state.unity_retry.is_none());
            return;
        }
        let mut socket = match listener.accept() {
            Ok((socket, _)) => socket,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            Err(e) => panic!("model listener: {e}"),
        };
        let prompt = read_model_request(&mut socket);
        assert!(prompt.contains("SandboxRetryMarker"));
        calls += 1;
        if calls == 1 {
            write!(socket, "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}").unwrap();
        } else {
            assert!(clicked);
            assert_eq!(calls, 2);
            let answer = json!({"segments":[{"text":"SandboxRetryDelivered"}]});
            let data = json!({"choices":[{"index":0,"message":{"role":"assistant","content":answer.to_string()},"finish_reason":"stop"}]}).to_string();
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", data.len(), data).unwrap();
        }
        socket.flush().unwrap();
    }
    panic!("Unity retry timeout, calls={calls} clicked={clicked}");
}

pub(super) mod hardcore_outage;
mod hardcore_personal;
