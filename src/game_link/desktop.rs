//! Connection-scoped Unity overlay. Never enters the game session/resume registry.
mod hub;
mod turn;
use super::{ConnectionLease, GameLinkConfig, GameLinkServices, read_bounded_line, unity_speech};
use crate::{
    character::CharacterId, game_context::GameRuntimeContext, settings::SettingsSnapshot,
    timeline::selection::TimelineSelection,
};
pub(crate) use hub::Hub;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashSet, io};
use tokio::{io::AsyncBufRead, sync::mpsc};
use turn::Turn;

const ROLE: &str = "desktop";
const LINE_LIMIT: usize = 262_144;

pub(super) fn requested(line: &str) -> bool {
    #[derive(Deserialize)]
    struct Header {
        client_role: String,
    }
    serde_json::from_str::<Header>(line).is_ok_and(|header| header.client_role == ROLE)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Hello {
    action: String,
    client_role: String,
    character: String,
}

impl Hello {
    fn parse(line: &str) -> Option<CharacterId> {
        use CharacterId::*;
        let hello: Self = serde_json::from_str(line).ok()?;
        if hello.action != "hello" || hello.client_role != ROLE {
            return None;
        }
        CharacterId::parse(&hello.character)
            .filter(|id| matches!(id, Kind | Crazy | Cappie | Mila | ShortHair | Sleepy))
    }
}

#[derive(Deserialize)]
struct Packet {
    client_role: String,
    session_id: String,
    character: String,
    #[serde(flatten)]
    command: Command,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    DesktopState {
        desktop_state: State,
    },
    CreateTask {
        req_id: String,
        #[serde(rename = "type")]
        kind: String,
        sender: String,
        participants: [String; 2],
        data: turn::Input,
        context: turn::Flags,
    },
    AsrPttState {
        active: bool,
        generation: u64,
        cancelled: bool,
    },
    SpeechState {
        active: bool,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct State {
    #[serde(default)]
    appearance: String,
    #[serde(default)]
    activity: String,
    #[serde(default)]
    seated_on: String,
    #[serde(default)]
    last_event: String,
    #[serde(default)]
    anchor_x: f32,
    #[serde(default)]
    anchor_y: f32,
    #[serde(default)]
    screen_width: u32,
    #[serde(default)]
    screen_height: u32,
    #[serde(default)]
    window_width: u32,
    #[serde(default)]
    window_height: u32,
    #[serde(default)]
    cursor_follow: bool,
    #[serde(default)]
    voice_input: bool,
    watching_screen: bool,
}

fn error(req_id: &str, reason: &str) -> Value {
    json!({"type":"error","req_id":req_id,"error":reason})
}

struct Session<'a> {
    lease: hub::Lease<'a>,
    id: String,
    selection: TimelineSelection,
    state: Option<State>,
    revision: u64,
    turn: Option<Turn>,
    seen: HashSet<String>,
    speech: unity_speech::ManualCapture,
    speaking: bool,
}

impl Session<'_> {
    fn runtime(&self) -> GameRuntimeContext {
        let mut runtime = GameRuntimeContext {
            revision: self.revision,
            ..Default::default()
        };
        if let Some(state) = &self.state {
            let mut observed = json!(state);
            observed["watching_screen"] = json!(self.lease.observing());
            runtime.world.insert("desktop_state".into(), observed);
        }
        runtime
    }

    fn send(&self, tx: &mpsc::Sender<Value>, mut frame: Value) -> io::Result<()> {
        frame["session_id"] = json!(self.id);
        frame["character"] = json!(self.lease.character);
        frame["client_role"] = json!(ROLE);
        if serde_json::to_string(&frame)?.encode_utf16().count() > LINE_LIMIT {
            return Err(io::Error::other("desktop response exceeds limit"));
        }
        tx.try_send(frame).map_err(io::Error::other)
    }

    fn parse(&self, line: &str) -> Result<Command, String> {
        let packet: Packet = serde_json::from_str(line).map_err(|_| "invalid desktop command")?;
        if packet.session_id != self.id
            || packet.client_role != ROLE
            || packet.character != self.lease.character.as_str()
        {
            return Err("invalid desktop route".into());
        }
        Ok(packet.command)
    }

    fn ack(&self, watching: bool, settings: &SettingsSnapshot, api: &GameLinkServices) -> Value {
        use crate::ai_runtime::{AiService, runtime_status::RuntimePhase};
        let preferences = &settings.values.speech.asr;
        let manual = !settings.values.game_link.ignore_requests
            && turn::fence(api, self.selection).is_ok()
            && unity_speech::manual_enabled(preferences)
            && api.speech_capture.recognizer.is_some()
            && api
                .speech_capture
                .runtime
                .snapshot()
                .service(AiService::Asr)
                .phase
                == RuntimePhase::ModelReady;
        let mode = match preferences.input_mode.as_str() {
            "push_to_talk" => "ptt",
            "radio" => "radio",
            _ => "",
        };
        json!({
            "type": "desktop_state_ack", "watching": watching,
            "microphone": { "status": if manual { "manual" } else { "unavailable" }, "mode": mode }
        })
    }

    async fn dispatch(
        &mut self,
        command: Command,
        api: &GameLinkServices,
        config: &GameLinkConfig,
        speech: &mpsc::Sender<Value>,
        connection: &ConnectionLease,
    ) -> Result<Option<Value>, String> {
        let settings = api
            .settings
            .snapshot_all()
            .map_err(|_| "settings unavailable")?;
        let policy = settings.values.game_link;
        if !policy.enabled || !policy.desktop_allowed || settings.closed {
            return Err("desktop disabled".into());
        }
        match command {
            Command::DesktopState {
                desktop_state: state,
            } => {
                if !(0.0..=1.0).contains(&state.anchor_x) || !(0.0..=1.0).contains(&state.anchor_y)
                {
                    return Err("invalid desktop anchor".into());
                }
                let allowed = turn::fence(api, self.selection).is_ok();
                let watching = self
                    .lease
                    .watch(state.watching_screen && allowed, &settings);
                self.revision += 1;
                self.state = Some(state);
                return Ok(Some(self.ack(watching, &settings, api)));
            }
            Command::CreateTask {
                req_id,
                kind,
                sender,
                participants,
                data,
                context,
            } => {
                if kind != "answer"
                    || sender != "Player"
                    || participants != ["Player", self.lease.character.as_str()]
                    || req_id.trim().is_empty()
                    || req_id.len() > 256
                    || req_id.chars().any(char::is_control)
                {
                    return Err("invalid desktop turn".into());
                }
                if let Some(active) = &self.turn {
                    if active.id == req_id {
                        return Ok(None);
                    }
                    return Err("desktop turn already in progress".into());
                }
                if self.seen.len() >= config.max_requests_per_session || self.seen.contains(&req_id)
                {
                    return Err("desktop request id unavailable".into());
                }
                let turn = Turn::submit(
                    api,
                    &self.lease,
                    self.selection,
                    req_id.clone(),
                    data,
                    context,
                    self.runtime(),
                )?;
                self.seen.insert(req_id);
                self.turn = Some(turn);
            }
            Command::AsrPttState {
                active,
                generation,
                cancelled,
            } => {
                let action = unity_speech::HoldAction::from_wire(active, cancelled)
                    .filter(|_| generation != 0)
                    .ok_or("invalid capture state")?;
                if action == unity_speech::HoldAction::Press {
                    turn::fence(api, self.selection)?;
                    if policy.ignore_requests
                        || (self.speaking && settings.values.speech.asr.pause_while_speaking)
                    {
                        return Err("capture blocked".into());
                    }
                }
                self.speech
                    .command(
                        &api.speech_capture,
                        speech,
                        &connection.stop,
                        self.id.clone(),
                        generation,
                        action,
                    )
                    .await;
            }
            Command::SpeechState { active } => {
                self.speaking = active;
                if active && settings.values.speech.asr.pause_while_speaking {
                    self.speech.cancel_active();
                }
            }
        }
        Ok(None)
    }
}

pub(super) async fn serve(
    hello: &str,
    reader: &mut (impl AsyncBufRead + Unpin),
    connection: &ConnectionLease,
    api: &GameLinkServices,
    config: &GameLinkConfig,
    tx: &mpsc::Sender<Value>,
) -> io::Result<()> {
    let mut settings = api.settings.observe().map_err(io::Error::other)?;
    let policy = settings.borrow_and_update().values.game_link;
    let Some(lease) = Hello::parse(hello)
        .filter(|_| policy.enabled && policy.desktop_allowed)
        .and_then(|character| api.desktop.acquire(character))
    else {
        return tx
            .send(error("", "desktop hello denied"))
            .await
            .map_err(io::Error::other);
    };
    let (selection, mut changed) = {
        let timeline = api
            .timeline
            .lock()
            .map_err(|_| io::Error::other("timeline unavailable"))?;
        (timeline.selection(), timeline.observe_selection())
    };
    let mut session = Session {
        id: lease.id.simple().to_string(),
        lease,
        selection,
        state: None,
        revision: 0,
        turn: None,
        seen: HashSet::new(),
        speech: Default::default(),
        speaking: false,
    };
    session.send(tx, json!({"type":"hello_ack","owns_player_input":false}))?;
    let (speech, mut events) = mpsc::channel::<Value>(config.outbound_capacity.max(1));
    let mut buffer = Vec::new();
    loop {
        tokio::select! {
            biased;
            _ = connection.stop.cancelled() => break,
            _ = changed.changed() => break,
            result = settings.changed() => {
                if result.is_err() { break; }
                let snapshot = settings.borrow_and_update().clone();
                let policy = snapshot.values.game_link;
                if snapshot.closed || !policy.enabled || !policy.desktop_allowed { break; }
                if policy.ignore_requests { session.speech.cancel_active(); }
                let requested = session.state.as_ref().is_some_and(|state| state.watching_screen);
                session.lease.watch(requested && turn::fence(api, selection).is_ok(), &snapshot);
            }
            Some(frame) = events.recv() => {
                if frame["session_id"] == session.id && turn::fence(api, selection).is_ok() {
                    session.send(tx, frame)?;
                }
            }
            snapshot = async {
                session.turn.as_mut().expect("active turn").next().await
            }, if session.turn.is_some() => {
                let (frame,done,audio) = session.turn.as_ref().expect("active turn").prepare(api, snapshot).await;
                if done { session.turn.take(); }
                session.send(tx, frame)?;
                if let Some(file)=audio {file.publish();}
            }
            incoming = read_bounded_line(reader, &mut buffer, LINE_LIMIT * 3) => {
                let Some(line) = incoming? else { break; };
                if line.encode_utf16().count() > LINE_LIMIT { break; }
                let result = match session.parse(&line) {
                    Ok(command) => session.dispatch(command, api, config, &speech, connection).await,
                    Err(reason) => Err(reason),
                };
                match result {
                    Ok(Some(frame)) => session.send(tx, frame)?,
                    Ok(None) => {}
                    Err(reason) => {
                        let request = serde_json::from_str::<Value>(&line).unwrap_or_default();
                        let id = request["req_id"].as_str().filter(|s| s.len() <= 256).unwrap_or_default();
                        session.send(tx, error(id, &reason))?;
                    }
                }
            }
        }
    }
    Ok(())
}
