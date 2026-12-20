//! Adapter for the Unity consolidated wire format. Core still owns request
//! admission, response validation, history and the active Timeline.
use super::{ConnectionLease, GameLinkConfig, GameLinkServices, Receipt, SessionProtocol, error};
use crate::{
    character::{AcceptedResponse, CharacterId},
    game_context::{GameExecutor, GameRuntimeContext, GameSkills, HardcoreTurnScope},
    identity::{EventId, RequestId},
    request::{
        InitiateRequest, ReactRequest, ReplyRequest, RequestHandle, RequestOutcome,
        RequestSnapshot, RequestSource, RequestState, SubmitError, TimelineFence,
    },
    settings::SettingsSnapshot,
    timeline::{
        camera_observation::{CameraFrame, CameraMode, CameraObservation},
        conversation::{ConversationAudience, ConversationMessage, ConversationSpeaker},
        domain::{EventKind, RequestEvidence, TimelineError, TimelineMessagePart},
        tv_observation::TvObservation,
        ingress::{SemanticBatch, SemanticEvent},
    },
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{io, sync::{Arc, Mutex}};
use tokio::sync::mpsc;
use uuid::Uuid;

mod service;

const PROTOCOL_VERSION: u64 = 1;
// Eight base64 JPEG frames plus the runtime snapshot and wire metadata.
pub(super) const MAX_COMMAND_BYTES: usize = 24 * 1024 * 1024;

#[derive(Deserialize)]
struct Header<'a> {
    action: &'a str,
}

pub(super) fn is_unity_frame(line: &str) -> bool {
    serde_json::from_str::<Header<'_>>(line).is_ok_and(|header| !header.action.is_empty())
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum Command {
    Hello {
        client_role: String,
    },
    GetSettings {},
    GetMusicBeats(super::unity_music::Request),
    Timeline {
        req_id: String,
        protocol_version: u64,
        command: String,
    },
    CreateTask(Task),
    ActionReceipt { character: CharacterId, data: ActionReceiptData },
    SpeechState { active: bool, character: String },
    AsrPttState { active: bool, session_id: String, generation: u64, cancelled: bool },
}

#[derive(Deserialize)]
struct ActionReceiptData {
    turn_uid: Uuid,
    receipts: Vec<Value>,
}

#[derive(Debug, Deserialize)]
struct Task {
    req_id: Uuid,
    #[serde(rename = "type")]
    kind: String,
    character: CharacterId,
    sender: String,
    #[serde(default)]
    participants: Vec<String>,
    #[serde(default)]
    origin_message_id: Option<String>,
    #[serde(default)]
    data: Map<String, Value>,
    #[serde(default)]
    context: Map<String, Value>,
}

fn unity_id(id: Uuid) -> String {
    id.simple().to_string()
}

#[derive(Default)]
pub(super) struct Connection {
    observation: Arc<tokio::sync::Mutex<()>>,
    speech: super::unity_speech::ManualCapture,
    speaking: Option<tokio::sync::watch::Sender<bool>>,
}

impl Connection {
    pub(super) async fn handle(
        &mut self,
        line: &str,
        lease: &mut ConnectionLease,
        api: &Arc<GameLinkServices>,
        config: &GameLinkConfig,
        beats: Option<&Arc<super::GameBeatService>>,
        tx: &mpsc::Sender<Value>,
    ) -> io::Result<()> {
        let wire: Value = match serde_json::from_str(line) {
            Ok(value) => value,
            Err(error_value) => return send(tx, error(None, "invalid_command", error_value)).await,
        };
        if wire.get("client_role").is_some_and(|role| role != "game")
            || wire["context"].get("desktop_mode") == Some(&Value::Bool(true))
        {
            return send(tx, error(None, "invalid_role", "expected Unity game role")).await;
        }
        let command = match Command::deserialize(&wire) {
            Ok(command) => command,
            Err(reason) => {
                if wire["action"] == "create_task" && wire["req_id"].is_string() {
                    let name = wire["character"].as_str().unwrap_or_default();
                    let kind = wire["type"].as_str().unwrap_or_default();
                    let data = TaskRoute::new(wire["req_id"].as_str().unwrap(), name, kind);
                    return send(tx, data.rejected(reason.to_string())).await;
                }
                return send(tx, error(None, "invalid_command", reason)).await;
            }
        };
        match command {
            Command::Hello { client_role } => {
                if client_role != "game" {
                    return send(tx, error(None, "invalid_role", "expected Unity game role")).await;
                }
                let session = match lease.session {
                    Some(session) => session,
                    None => match lease.sessions.create(
                        lease.connection,
                        tx.clone(),
                        lease.stop.clone(),
                        config.max_sessions,
                        config.disconnected_session_ttl,
                        SessionProtocol::Unity,
                    ) {
                        Ok((session, _)) => {
                            lease.session = Some(session);
                            session
                        }
                        Err(error_value) => {
                            return send(tx, error(None, "ownership_denied", error_value)).await;
                        }
                    },
                };
                send(tx, json!({
                    "type": "hello_ack", "protocol_version": PROTOCOL_VERSION,
                    "session_id": unity_id(session), "client_role": client_role, "owns_player_input": true,
                    "novel_protocol_version": crate::game_context::novel::VERSION,
                })).await?;
                let snapshot = api.settings.snapshot_all().map_err(io::Error::other)?;
                send(tx, settings_frame(&snapshot)).await?;
                if self.speaking.is_none() {
                    self.speaking = Some(super::unity_speech::supervise_continuous(
                        api.speech_capture.clone(), tx.clone(), lease.stop.clone(), unity_id(session),
                    ));
                }
                Ok(())
            }
            Command::GetMusicBeats(request) => super::unity_music::handle(request, beats, lease, tx).await,
            Command::GetSettings {} => {
                let snapshot = api.settings.snapshot_all().map_err(io::Error::other)?;
                send(tx, settings_frame(&snapshot)).await
            }
            Command::Timeline {
                req_id,
                protocol_version,
                command,
            } => {
                let result = if protocol_version != PROTOCOL_VERSION {
                    Err(TimelineError::Invalid("unsupported Unity session protocol"))
                } else {
                    let read_only = matches!(
                        command.as_str(),
                        "catalog" | "hardcore_readiness" | "status"
                    );
                    if !read_only && lease.session.is_none() {
                        Err(TimelineError::Invalid("Unity game hello is required"))
                    } else {
                        timeline_command(api, &command, wire)
                    }
                };
                let response = match result {
                    Ok(body) => json!({
                        "type": "timeline_result", "protocol_version": PROTOCOL_VERSION,
                        "req_id": req_id, "ok": true, "body": body,
                    }),
                    Err(error) => json!({
                        "type": "timeline_result", "protocol_version": PROTOCOL_VERSION,
                        "req_id": req_id, "ok": false, "error": "TimelineError", "message": error.to_string(),
                    }),
                };
                send(tx, response).await
            }
            Command::CreateTask(task) => self.create_task(task, wire, lease, api, config, tx).await,
            Command::ActionReceipt { character, data } => {
                let result = if lease.session.is_some() {
                    record_action_receipts(api, character, data)
                } else {
                    Err(TimelineError::Invalid("Unity game hello is required"))
                };
                send(tx, result.unwrap_or_else(|reason| error(None, "action_receipt_rejected", reason))).await
            }
            Command::AsrPttState { active, session_id, generation, cancelled } => {
                if !lease.session.is_some_and(|session| unity_id(session) == session_id) || (active && cancelled) {
                    return send(tx, error(None, "invalid_capture", "invalid Unity speech session or state")).await;
                }
                self.speech.command(&api.speech_capture, tx, &lease.stop, session_id, generation, active, cancelled).await;
                Ok(())
            }
            Command::SpeechState { active, character } => {
                if let Some(speaking) = &self.speaking {
                    speaking.send_replace(active);
                    tracing::trace!(active, %character, "Unity speech state");
                }
                Ok(())
            }
        }
    }

    async fn create_task(
        &self,
        task: Task,
        wire: Value,
        lease: &ConnectionLease,
        api: &Arc<GameLinkServices>,
        config: &GameLinkConfig,
        tx: &mpsc::Sender<Value>,
    ) -> io::Result<()> {
        let mut route = TaskRoute::new(
            wire["req_id"].as_str().expect("decoded task id"),
            task.character.as_str(),
            &task.kind,
        );
        if api.desktop.owns(task.character) {
            return send(tx, route.rejected("character is on desktop")).await;
        }
        let scope = match task.exact_scope() {
            Ok(scope) => scope,
            Err(error) => return send(tx, route.rejected(error)).await,
        };
        if scope.is_some() {
            route.data["hardcore_actor_memory"] = task.context["hardcore_actor_memory"].clone();
        }
        let Some(session) = lease.session else {
            return send(tx, route.rejected("Unity game hello is required")).await;
        };
        if !lease.sessions.is_active(session, lease.connection) || lease.stop.is_cancelled() {
            return send(tx, route.rejected("Unity game no longer owns this connection")).await;
        }
        let receipt = lease.sessions.receipt(session, task.req_id);
        if matches!(task.kind.as_str(), "system_info_flush" | "game_master_observe") {
            let service = service::Dispatch { api, lease, session, tx, max: config.max_requests_per_session };
            return service.start(task, route, wire, receipt, &self.observation).await;
        }
        if task.character == CharacterId::GameMaster || matches!(receipt, Some((_, Receipt::UnityService(..)))) {
            return send(tx, route.rejected("invalid service task identity")).await;
        }
        let durable = scope.is_none() && task.is_player_reply();
        if let Some((fingerprint, Receipt::Request(handle))) = receipt {
            let frame = if wire != fingerprint {
                route.rejected("task request identity was reused for another turn")
            } else if durable {
                match recover_player_task(api, &task, &wire, &route) {
                    Ok(PlayerRecovery::Terminal(frame)) => refresh_voice_path(frame),
                    Ok(PlayerRecovery::Running(handle)) => route.update(&handle.snapshot()),
                    Ok(PlayerRecovery::Submit { .. }) => route.rejected("task recovery has no matching live request"),
                    Err(error) => route.rejected(error),
                }
            } else {
                let validation = api.timeline.lock().map_err(|_| "timeline poisoned".to_owned()).and_then(|timeline| {
                    timeline.assert_game_scope(task.character, scope.as_ref()).and_then(|_| timeline.assert_gameplay_ready()).map_err(|error| error.to_string())
                });
                match validation {
                    Ok(()) => route.update(&handle.snapshot()),
                    Err(error) => route.rejected(error),
                }
            };
            return send(tx, frame).await;
        }
        if let Err(reason) = lease
            .sessions
            .can_record(session, config.max_requests_per_session)
        {
            return send(tx, route.rejected(reason)).await;
        }
        let id = RequestId(task.req_id);
        let delivery_scope = scope.clone();
        let character = task.character;
        let handle = if durable {
            let recovery = recover_player_task(api, &task, &wire, &route);
            match recovery {
                Ok(PlayerRecovery::Terminal(frame)) => return send(tx, refresh_voice_path(frame)).await,
                Ok(PlayerRecovery::Running(handle)) => Ok(handle),
                Ok(PlayerRecovery::Submit { input_exists }) => {
                    task.submit(api, session, scope, Some((id, input_exists)))
                }
                Err(error) => Err(error),
            }
        } else {
            task.submit(api, session, scope, None)
        };
        let handle = match handle {
            Ok(handle) => handle,
            Err(error) => return send(tx, route.rejected(error)).await,
        };
        if let Err(error) = lease.sessions.record(
            session,
            task.req_id,
            wire,
            Receipt::Request(handle.clone()),
            config.max_requests_per_session,
        ) {
            handle.cancel();
            return send(tx, route.rejected(error)).await;
        }
        let sessions = Arc::clone(&lease.sessions);
        let stop = lease.stop.clone();
        let api = Arc::clone(api);
        tokio::spawn(async move {
            let mut observer = handle.observe();
            loop {
                tokio::select! {
                    _ = stop.cancelled(), if !durable => break,
                    result = observer.next() => match result {
                        Ok(Some(snapshot)) => {
                            if let Some(scope) = &delivery_scope {
                                let valid = api.timeline.lock().map_err(|_| "timeline poisoned".to_owned()).and_then(|timeline| {
                                    timeline.assert_game_scope(character, Some(scope))
                                        .and_then(|_| timeline.assert_gameplay_ready())
                                        .map_err(|error| error.to_string())
                                });
                                if let Err(reason) = valid {
                                    handle.cancel();
                                    if !stop.is_cancelled() {
                                        sessions.push(session, route.rejected(reason)).await;
                                    }
                                    break;
                                }
                            }
                            let frame = route.update(&snapshot);
                            if durable && snapshot.is_resolved() {
                                if let Err(error) = finish_player_task(&api.timeline, id, &frame) {
                                    tracing::warn!(%id, %error, "Unity delivery receipt could not be persisted");
                                }
                            }
                            if !stop.is_cancelled() {
                                sessions.push(session, frame).await;
                            }
                        }
                        _ => break,
                    },
                }
            }
        });
        Ok(())
    }
}

fn record_action_receipts(api: &GameLinkServices, character: CharacterId, data: ActionReceiptData) -> Result<Value, TimelineError> {
    let mut timeline = api.timeline.lock().map_err(|_| TimelineError::Storage("timeline poisoned".into()))?;
    timeline.assert_sandbox_write()?;
    let received = data.receipts.len();
    let mut stored = 0;
    let mut invalid = 0;
    for item in data.receipts.into_iter().take(64) {
        let segment = item["segment"].as_u64().filter(|value| *value <= 255);
        let index = item["index"].as_u64().filter(|value| *value <= 255);
        let sequence = item["seq"].as_u64();
        let field = item["field"].as_str().filter(|value| !value.is_empty() && value.len() <= 32 && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'));
        let status = item["status"].as_str().filter(|value| matches!(*value, "started" | "queued" | "failed" | "rejected" | "cancelled" | "applied" | "completed" | "skipped"));
        let (Some(segment), Some(index), Some(sequence), Some(field), Some(status)) = (segment, index, sequence, field, status) else {
            invalid += 1;
            continue;
        };
        let detail = item["detail"].as_str().unwrap_or_default().chars().take(200).collect::<String>();
        let receipt = json!({"segment": segment, "index": index, "seq": sequence, "field": field, "status": status, "detail": detail, "turn_uid": data.turn_uid});
        stored += usize::from(timeline.record_unity_action_receipt(character, RequestId(data.turn_uid), receipt)?);
    }
    Ok(json!({"type":"action_receipt_ack", "turn_uid": data.turn_uid, "stored": stored, "received": received,
        "truncated": received.saturating_sub(64), "invalid": invalid}))
}

enum PlayerRecovery {
    Submit { input_exists: bool },
    Running(RequestHandle),
    Terminal(Value),
}

fn finish_player_task(
    timeline: &Mutex<crate::timeline::SessionTimeline>, id: RequestId, frame: &Value,
) -> Result<(), TimelineError> {
    timeline.lock().map_err(|_| TimelineError::Storage("timeline poisoned".into()))?
        .finish_unity_player_task(id, frame)
}

fn recover_player_task(
    api: &GameLinkServices, task: &Task, wire: &Value, route: &TaskRoute,
) -> Result<PlayerRecovery, String> {
    let id = RequestId(task.req_id);
    let fingerprint = ring::digest::digest(&ring::digest::SHA256,
        &serde_json::to_vec(wire).map_err(|error| error.to_string())?);
    let fingerprint = fingerprint.as_ref().iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    let active = api.chat.active_request(id).map_err(|error| error.to_string())?;
    let timeline = api.timeline.lock().map_err(|_| "timeline poisoned")?;
    if let Some(mut frame) = timeline.unity_player_task(id, task.character, &fingerprint).map_err(|error| error.to_string())? {
        frame["body"]["data"]["event_type"] = route.data["event_type"].clone();
        return Ok(PlayerRecovery::Terminal(frame));
    }
    if let Some(handle) = active {
        if handle.snapshot().metadata.character_id != task.character
            || handle.snapshot().metadata.intent != crate::interaction::TurnIntent::Reply(EventId(task.req_id))
        {
            return Err("task request identity belongs to another character".into());
        }
        return Ok(PlayerRecovery::Running(handle));
    }
    let evidence = timeline.request_evidence_at(task.character, id, timeline.anchor())
        .map_err(|error| error.to_string())?;
    match evidence {
        RequestEvidence::NoRecord => Ok(PlayerRecovery::Submit { input_exists: false }),
        RequestEvidence::PlayerInput(fact) if fact.draft.id == EventId(task.req_id) => {
            Ok(PlayerRecovery::Submit { input_exists: true })
        }
        RequestEvidence::AcceptedReply(fact) => {
            let frame = recovered_reply(route, id, &fact)?;
            timeline.finish_unity_player_task(id, &frame).map_err(|error| error.to_string())?;
            Ok(PlayerRecovery::Terminal(frame))
        }
        _ => Err("task request identity belongs to another input".into()),
    }
}

fn recovered_reply(route: &TaskRoute, id: RequestId, fact: &crate::timeline::domain::TimelineFact) -> Result<Value, String> {
    // The canonical commit can survive an interrupted Unity delivery. Its
    // dialogue is recoverable; commands of uncertain execution are never replayed.
    let segments = fact.draft.payload.get("content").ok_or("accepted reply has no content")?;
    let text = crate::timeline::conversation::spoken_text(segments).ok_or("accepted reply has invalid content")?;
    Ok(route.frame(id.0, 1, "SUCCESS", json!({
        "response_protocol_version": crate::generation::RESPONSE_PROTOCOL_VERSION,
        "response": text, "segments": segments, "message_id": unity_id(fact.draft.id.0),
    }), None))
}

/// Resolve committed replies before session admission is exposed or a pending
/// world transition can gate normal game requests. Never dispatch a provider.
pub(crate) fn recover_committed_deliveries(timeline: &crate::timeline::SessionTimeline) -> Result<(), TimelineError> {
    for (request, character, fact) in timeline.pending_unity_player_replies()? {
        let route = TaskRoute::new(&unity_id(request), character.as_str(), "answer");
        let frame = recovered_reply(&route, RequestId(request), &fact).map_err(TimelineError::Storage)?;
        timeline.finish_unity_player_task(RequestId(request), &frame)?;
    }
    Ok(())
}

async fn send(tx: &mpsc::Sender<Value>, frame: Value) -> io::Result<()> {
    tx.send(frame).await.map_err(io::Error::other)
}

pub(super) fn settings_frame(snapshot: &SettingsSnapshot) -> Value {
    let camera = snapshot.values.capture.effective_game_camera();
    let enabled = camera.enabled && !snapshot.values.game_link.ignore_requests;
    let asr = &snapshot.values.speech.asr;
    json!({
        "type": "loaded_settings",
        "body": {
            "settings_revision": snapshot.revision,
            "IGNORE_GAME_REQUESTS": snapshot.values.game_link.ignore_requests,
            "MITA_DIALOGUE_AUTO": snapshot.values.dialogue.automatic,
            "DIALOGUE_AUTO_ROUNDS": snapshot.values.dialogue.minimum_rounds,
            "DIALOGUE_MAX_CHAIN_TURNS": snapshot.values.dialogue.maximum_chain_turns,
            "DIALOGUE_MAX_CONTINUES": snapshot.values.dialogue.maximum_continuations,
            "ENABLE_IMAGE_ANALYSIS": snapshot.values.capture.game_images_allowed,
            "MITA_CAMERA_ENABLED": enabled && (camera.on_demand || camera.continuous),
            "MITA_CAMERA_ON_DEMAND": enabled && camera.on_demand,
            "MITA_CAMERA_CONTINUOUS": enabled && camera.continuous,
            "MITA_CAMERA_INTERVAL": f64::from(camera.interval_ms) / 1000.0,
            "MITA_CAMERA_MAX_FRAMES": camera.max_frames,
            "MITA_CAMERA_FRAMES_TO_SEND": camera.frames_to_send.min(camera.max_frames),
            "MITA_CAMERA_JPEG_QUALITY": camera.jpeg_quality,
            "MITA_CAMERA_USE_FILE_TRANSFER": false,
            "IMAGE_TRANSPORT_MODE": "socket",
            "MIC_ACTIVE": asr.enabled,
            "MIC_INSTANT_SENT": asr.instant_send,
            "MIC_MUTE_WHILE_SPEAKING": asr.pause_while_speaking,
            "ASR_INPUT_MODE": match asr.input_mode.as_str() {
                "push_to_talk" => "ptt",
                "radio" => "radio",
                _ => "vad",
            },
        },
    })
}

fn timeline_command(
    api: &GameLinkServices,
    command: &str,
    intent: Value,
) -> Result<Value, TimelineError> {
    let mut result = api.timeline
        .lock()
        .map_err(|_| TimelineError::Storage("timeline poisoned".into()))?
        .unity_session_command(command, intent)?;
    if command == "hardcore_readiness" {
        let enabled = api.settings.snapshot_all().is_ok_and(|settings| {
            settings.values.game_link.enabled && !settings.values.game_link.ignore_requests
        });
        if !enabled {
            result["capabilities"]["exact_player_gameplay"] = json!(false);
            result["capabilities"]["exact_single_owner_text_preview"] = json!(false);
        }
    }
    Ok(result)
}

impl Task {
    fn audience(&self) -> ConversationAudience {
        let mut audience = ConversationAudience::player_to(self.character);
        for participant in &self.participants {
            if let Some(character) = CharacterId::parse(participant) {
                audience.seen_by.insert(character);
                audience
                    .participants
                    .insert(ConversationSpeaker::Character(character));
            }
        }
        audience
    }

    fn exact_scope(&self) -> Result<Option<HardcoreTurnScope>, String> {
        let Some(stamp) = self.context.get("hardcore_actor_memory") else {
            return Ok(None);
        };
        let scope = HardcoreTurnScope::deserialize(stamp)
            .map_err(|_| "invalid exact Hardcore actor scope")?;
        let dialogue = self.context.get("dialogue").ok_or("missing exact Hardcore recipient")?;
        let participants = dialogue["participants"].as_array().ok_or("missing exact Hardcore participant")?;
        if !matches!(self.kind.as_str(), "answer" | "react")
            || self.sender != "Player"
            || self.origin_message_id.is_some()
            || !self.participants.is_empty()
            || dialogue["speaker_actor_id"] != "Player"
            || dialogue["responder_actor_id"].as_str() != Some(&scope.actor_instance_id)
            || participants.len() != 1
            || participants[0]["actor_id"].as_str() != Some(&scope.actor_instance_id)
            || participants[0]["character_id"] != scope.character_id.as_str()
            || scope.character_id != self.character
            || self.context.get("image_base64_list").is_some_and(|images| images.as_array().is_none_or(|images| !images.is_empty()))
            || self.context.get("exact_gameplay_context").and_then(Value::as_str)
                .is_none_or(|value| value.trim().is_empty() || value.chars().count() > 131_072)
        {
            return Err("Hardcore dialogue does not match the exact recipient".into());
        }
        Ok(Some(scope))
    }

    fn game_context(&self, scope: Option<HardcoreTurnScope>) -> Result<Arc<GameRuntimeContext>, String> {
        if self.character.runtime_profile().visual_novel {
            let novel = crate::game_context::novel::scene_state(self.context.get("novel")).map_err(str::to_owned)?;
            let context = GameRuntimeContext {
                revision: 1,
                scene: Some("TwoDHouse".into()),
                world: Map::from_iter([("novel".into(), novel)]),
                executor: GameExecutor::Novel,
                hardcore_scope: scope,
                ..GameRuntimeContext::default()
            };
            context.validate().map_err(str::to_owned)?;
            return Ok(Arc::new(context));
        }
        let mut world = Map::new();
        let scene = if scope.is_some() {
            world.insert(
                "exact_gameplay_context".into(),
                self.context["exact_gameplay_context"].clone(),
            );
            None
        } else {
            let name = |value: &Value| {
                value
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
            };
            let legacy = self
                .context
                .get("world_id")
                .and_then(name)
                .or_else(|| name(self.context.get("dialogue")?.get("world_id")?));
            let player = self
                .context
                .get("worldPlayer")
                .and_then(name)
                .or_else(|| legacy.clone());
            let scene = self
                .context
                .get("worldMita")
                .and_then(name)
                .or(legacy)
                .or_else(|| player.clone());
            if let Some(player) = player {
                world.insert("worldPlayer".into(), Value::String(player));
            }
            if let Some(scene) = &scene {
                world.insert("worldMita".into(), Value::String(scene.clone()));
            }
            for key in [
                "world_state",
                "runtime_rules",
                "runtime_static_catalog",
                "runtime_capabilities",
                "intent_rules",
                "character_world_context",
            ] {
                if let Some(text) = self.context.get(key).and_then(Value::as_str) {
                    world.insert(key.into(), Value::from(text));
                }
            }
            for key in [
                "roomMita",
                "roomPlayer",
                "distance",
                "prompt_contract_version",
            ] {
                if let Some(value) = self
                    .context
                    .get(key)
                    .filter(|value| value.is_number() || value.is_string())
                {
                    world.insert(key.into(), value.clone());
                }
            }
            if let Some(mechanics) = self
                .context
                .get("scene_mechanics")
                .filter(|value| value.is_array())
            {
                world.insert("scene_mechanics".into(), mechanics.clone());
            }
            crate::game_context::unity_prompt::project_turn(
                &self.context,
                self.character,
                &mut world,
            );
            scene
        };
        let context = GameRuntimeContext {
            revision: 1,
            scene,
            world,
            capabilities: Vec::new(),
            executor: GameExecutor::Unity,
            hardcore_scope: scope,
            current_observation: None,
            skills: self
                .context
                .get("skills_catalog")
                .map(GameSkills::deserialize)
                .transpose()
                .map_err(|error| error.to_string())?
                .unwrap_or_default(),
        };
        context.validate().map_err(str::to_owned)?;
        Ok(Arc::new(context))
    }

    fn text(&self, keys: &[&str]) -> Option<&str> {
        keys.iter().find_map(|key| {
            self.data
                .get(*key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
        })
    }

    fn reaction_events(
        &self,
        audience: &ConversationAudience,
    ) -> Result<Vec<SemanticEvent>, String> {
        use crate::game_context::unity_prompt::{neutralize, visible_to};

        if !visible_to(&self.data, self.character) {
            return Err("reaction has no visible reason".into());
        }
        let batch = match self.data.get("reaction_events") {
            Some(Value::Array(items)) if !items.is_empty() => Some(items),
            None | Some(Value::Array(_)) => None,
            _ => return Err("invalid reaction events".into()),
        };
        // A batch's outer reason repeats its latest entry, possibly for another observer.
        let mut events = Vec::new();
        let mut add = |item: &Map<String, Value>| {
            let field = |key| {
                item.get(key)
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            };
            let Some(reason) = field("reason_content").or_else(|| field("reason")) else {
                return;
            };
            let observers = audience
                .seen_by
                .iter()
                .copied()
                .filter(|&id| visible_to(&self.data, id) && visible_to(item, id));
            let mut event = SemanticEvent::new(EventKind::UnityEvent, observers);
            let mut text = neutralize(reason);
            if let Some(kind) = field("reason_type") {
                text = neutralize(&format!("[{kind}] {text}"));
            }
            let count = item
                .get("count")
                .and_then(Value::as_u64)
                .unwrap_or(1)
                .min(1000);
            if count > 1 {
                text.push_str(&format!(" (×{count})"));
            }
            event.payload.insert("text".into(), Value::String(text));
            events.push(event);
        };
        if let Some(items) = batch {
            for item in items
                .iter()
                .filter_map(Value::as_object)
                .filter(|item| visible_to(item, self.character))
                .take(24)
            {
                add(item);
            }
        } else {
            add(&self.data);
        }
        let (last, earlier) = events
            .split_last_mut()
            .ok_or("reaction has no visible reason")?;
        last.id = EventId(self.req_id);
        for (index, event) in earlier.iter_mut().enumerate() {
            let key = format!("unity:react:{}:{index}", self.req_id);
            let digest = ring::digest::digest(&ring::digest::SHA256, key.as_bytes());
            let mut id = [0; 16];
            id.copy_from_slice(&digest.as_ref()[..16]);
            event.id = EventId(Uuid::from_bytes(id));
        }
        Ok(events)
    }

    fn is_player_reply(&self) -> bool {
        matches!(self.kind.as_str(), "answer" | "easel_drawing")
            && self.sender.eq_ignore_ascii_case("Player")
    }

    fn attach_easel_drawing(
        &self,
        api: &GameLinkServices,
        message: &mut ConversationMessage,
    ) -> Result<(), String> {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        use crate::{
            timeline::visual_assets,
            vision::{ImageInput, MAX_FILE_BYTES, Perspective, Trigger, VisualSource},
        };

        let settings = api.settings.snapshot_all().map_err(|error| error.to_string())?;
        if settings.values.game_link.ignore_requests || !settings.values.capture.game_images_allowed {
            return Err("Blocked by settings".into());
        }
        if self.context.get("image_source").and_then(Value::as_str) != Some("easel")
            || self.context.get("image_manifest_path").is_some_and(|path| !path.is_null())
        {
            return Err("easel drawings require socket transfer from the in-game easel".into());
        }
        let frames = self
            .context
            .get("image_base64_list")
            .and_then(Value::as_array)
            .ok_or("easel drawing contains no image")?;
        let [frame] = frames.as_slice() else {
            return Err("easel drawing requires exactly one image".into());
        };
        let encoded = frame.as_str().ok_or("easel drawing is not base64")?;
        if encoded.len() > MAX_FILE_BYTES.div_ceil(3) * 4 {
            return Err("easel drawing exceeds its size limit".into());
        }
        let bytes = STANDARD
            .decode(encoded)
            .map_err(|_| "invalid easel drawing base64")?;
        let media_type = match image::guess_format(&bytes) {
            Ok(image::ImageFormat::Jpeg) => "image/jpeg",
            Ok(image::ImageFormat::Png) => "image/png",
            _ => return Err("easel drawing image bytes must be JPEG or PNG".into()),
        };
        let store = api.timeline_assets.as_ref().ok_or("Timeline asset owner unavailable")?;
        let prepared = visual_assets::prepare(
            store,
            VisualSource::Easel,
            Perspective::Player,
            Trigger::ExplicitSend,
            &[ImageInput { media_type, bytes: &bytes }],
        )
        .map_err(|error| error.to_string())?;
        if api.settings.snapshot_all().map_err(|error| error.to_string())?.revision != settings.revision {
            return Err("settings changed during easel drawing import".into());
        }

        let mut text = "[Easel drawing] The player is showing you their drawing from the in-game easel.".to_owned();
        if let Some(prompt) = self.text(&["message"]) {
            text.push('\n');
            text.push_str(prompt);
        }
        let parts = std::iter::once(TimelineMessagePart::Text { text })
            .chain(prepared.assets.into_iter().map(|asset| TimelineMessagePart::Image { asset }))
            .collect::<Vec<_>>();
        message.content = serde_json::to_value(parts).expect("typed message parts serialize to JSON");
        message.visual_provenance = Some(prepared.provenance);
        Ok(())
    }

    fn attach_turn_observation(
        &self,
        api: &GameLinkServices,
        session: Uuid,
        context: &mut Arc<GameRuntimeContext>,
    ) -> Result<(), String> {
        self.attach_tv_observation(api, context)?;
        if self.context.get("image_source").and_then(Value::as_str) == Some("mita_camera") {
            if let Some(event) = self.publish_camera_frames(api, session, CameraMode::Continuous)? {
                Arc::make_mut(context).current_observation = Some(event);
            }
        }
        Ok(())
    }

    fn publish_camera_frames(
        &self,
        api: &GameLinkServices,
        session: Uuid,
        mode: CameraMode,
    ) -> Result<Option<EventId>, String> {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        use crate::{
            timeline::visual_assets,
            vision::{ImageInput, MAX_CAPTURE_BYTES, MAX_GAME_CAMERA_FRAMES, Perspective, Trigger, VisualSource},
        };

        let settings = api.settings.snapshot_all().map_err(|error| error.to_string())?;
        let camera = settings.values.capture.effective_game_camera();
        let enabled = camera.enabled && !settings.values.game_link.ignore_requests && match mode {
            CameraMode::Continuous => camera.continuous,
            CameraMode::OnDemand => camera.on_demand,
        };
        if !enabled {
            return match mode {
                CameraMode::Continuous => Ok(None),
                CameraMode::OnDemand => Err("in-game camera snapshots are disabled".into()),
            };
        }
        if self.context.get("image_manifest_path").is_some_and(|path| !path.is_null()) {
            return Err("in-game camera requires socket transfer".into());
        }
        let encoded = self.context.get("image_base64_list").and_then(Value::as_array)
            .ok_or("camera observation contains no frames")?;
        if encoded.is_empty() || encoded.len() > MAX_GAME_CAMERA_FRAMES.min(camera.frames_to_send.min(camera.max_frames).into()) {
            return Err("invalid camera frame count".into());
        }
        let admission = {
            let timeline = api.timeline.lock().map_err(|_| "timeline poisoned")?;
            timeline.assert_sandbox_write().map_err(|error| error.to_string())?;
            timeline.admission(self.character, timeline.selection()).map_err(|error| error.to_string())?
        };
        // Unity sends newest first. Timeline and providers present visual sequences chronologically.
        let bytes = encoded.iter().rev().map(|value| {
            let encoded = value.as_str().ok_or("camera frame is not base64")?;
            if encoded.len() > MAX_CAPTURE_BYTES.div_ceil(3) * 4 {
                return Err("camera frame exceeds its size limit");
            }
            STANDARD.decode(encoded).map_err(|_| "invalid camera frame base64")
        }).collect::<Result<Vec<_>, _>>()?;
        let assets = api.timeline_assets.as_ref().ok_or("Timeline asset owner unavailable")?;
        let inputs = bytes.iter().map(|bytes| ImageInput { media_type: "image/jpeg", bytes }).collect::<Vec<_>>();
        let trigger = if mode == CameraMode::OnDemand {
            Trigger::OnDemand
        } else if self.kind == "answer" {
            Trigger::PlayerTurn
        } else {
            Trigger::AutomaticReaction
        };
        let prepared = visual_assets::prepare(assets, VisualSource::MitaCamera, Perspective::Character, trigger, &inputs)
            .map_err(|error| error.to_string())?;
        let current = api.settings.snapshot_all().map_err(|error| error.to_string())?;
        if current.values.capture.effective_game_camera() != camera || current.values.game_link.ignore_requests {
            return Err("camera settings changed during capture".into());
        }
        let event_id = if mode == CameraMode::OnDemand {
            EventId(self.req_id)
        } else {
            let key = format!("unity:continuous-camera:{}:{}", self.req_id, self.character);
            let digest = ring::digest::digest(&ring::digest::SHA256, key.as_bytes());
            let mut id = [0; 16];
            id.copy_from_slice(&digest.as_ref()[..16]);
            EventId(Uuid::from_bytes(id))
        };
        let time = crate::timeline::domain::EventDraft::new(EventKind::CharacterObservation).occurred_at_unix_ms;
        let observation = CameraObservation {
            event_id,
            character: self.character,
            occurred_at_unix_ms: time,
            game_session: (mode == CameraMode::OnDemand).then_some(session),
            mode,
            provenance: prepared.provenance,
            frames: prepared.assets.into_iter().map(|asset| CameraFrame { captured_at_unix_ms: None, asset }).collect(),
        };
        api.timeline.lock().map_err(|_| "timeline poisoned")?.publish_camera_observation(admission, observation)
            .map_err(|error| error.to_string())?;
        Ok(Some(event_id))
    }

    fn attach_tv_observation(&self, api: &GameLinkServices, context: &mut Arc<GameRuntimeContext>) -> Result<(), String> {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        use crate::{timeline::visual_assets, vision::{ImageInput, Perspective, Trigger, VisualSource, MAX_TV_FRAMES, MAX_CAPTURE_BYTES}};

        let tv_images = self.context.get("image_source").and_then(Value::as_str) == Some("tv_observer");
        let Some(metadata) = self.context.get("tv_observation") else {
            return if tv_images { Err("TV frames require observation metadata".into()) } else { Ok(()) };
        };
        if context.hardcore_scope.is_some() {
            return Err("TV observations require the Sandbox task route".into());
        }
        let settings = api.settings.snapshot_all().map_err(|error| error.to_string())?;
        if settings.values.game_link.ignore_requests {
            return Err("Blocked by settings".into());
        }
        let automatic = self.kind == "react";
        let admission = {
            let timeline = api.timeline.lock().map_err(|_| "timeline poisoned")?;
            timeline.assert_sandbox_write().map_err(|error| error.to_string())?;
            timeline.admission(self.character, timeline.selection()).map_err(|error| error.to_string())?
        };
        let mut frames = Vec::new();
        let observation = if tv_images && settings.values.capture.game_images_allowed {
            if self.context.get("image_manifest_path").is_some_and(|path| !path.is_null()) {
                return Err("TV images require socket transfer".into());
            }
            let encoded = match self.context.get("image_base64_list") {
                None | Some(Value::Null) => &[][..],
                Some(value) => value.as_array().ok_or("invalid TV frame list")?.as_slice(),
            };
            if encoded.len() > MAX_TV_FRAMES || metadata["frame_count"].as_u64() != Some(encoded.len() as u64) {
                return Err("TV observation does not match the attached frames".into());
            }
            let observation = TvObservation::from_wire(metadata, encoded.len(), automatic)?;
            let bytes = encoded.iter().map(|value| {
                let frame = value.as_str().ok_or("TV frame is not base64")?;
                if frame.len() > MAX_CAPTURE_BYTES.div_ceil(3) * 4 {
                    return Err("TV frame exceeds its size limit");
                }
                STANDARD.decode(frame).map_err(|_| "invalid TV frame base64")
            }).collect::<Result<Vec<_>, _>>()?;
            if !bytes.is_empty() {
                let assets = api.timeline_assets.as_ref().ok_or("Timeline asset owner unavailable")?;
                let inputs = bytes.iter().map(|bytes| ImageInput { media_type: "image/jpeg", bytes }).collect::<Vec<_>>();
                let trigger = if automatic { Trigger::AutomaticReaction } else { Trigger::PlayerTurn };
                frames = visual_assets::prepare(assets, VisualSource::TvObserver, Perspective::Character, trigger, &inputs)
                    .map_err(|error| error.to_string())?.assets;
            }
            observation
        } else {
            TvObservation::from_wire(metadata, 0, automatic)?
        };
        if api.settings.snapshot_all().map_err(|error| error.to_string())?.revision != settings.revision {
            return Err("settings changed during TV observation".into());
        }
        let fact = api.timeline.lock().map_err(|_| "timeline poisoned")?
            .publish_tv_observation(admission, self.character, RequestId(self.req_id), observation, frames)
            .map_err(|error| error.to_string())?;
        Arc::make_mut(context).current_observation = Some(fact.draft.id);
        Ok(())
    }

    fn submit(
        &self, api: &GameLinkServices, session: Uuid, scope: Option<HardcoreTurnScope>,
        durable: Option<(RequestId, bool)>,
    ) -> Result<RequestHandle, String> {
        let mut context = self.game_context(scope)?;
        let source = RequestSource::Game(session);
        let audience = self.audience();
        {
            let timeline = api.timeline.lock().map_err(|_| "timeline poisoned")?;
            timeline.assert_game_scope(self.character, context.hardcore_scope.as_ref()).map_err(|error| error.to_string())?;
            timeline.assert_gameplay_ready().map_err(|error| error.to_string())?;
        }
        match self.kind.as_str() {
            "answer" | "easel_drawing" if self.is_player_reply() => {
                let drawing = self.kind == "easel_drawing";
                let text = if drawing {
                    ""
                } else {
                    let text = self.text(&["message"]).ok_or("player message is empty")?;
                    self.attach_turn_observation(api, session, &mut context)?;
                    text
                };
                let mut message = ConversationMessage::new(
                    unity_id(self.req_id),
                    ConversationSpeaker::Player,
                    json!(text),
                    audience.seen_by.iter().copied(),
                );
                message.id = EventId(self.req_id);
                message.audience = audience.clone();
                if drawing && !durable.is_some_and(|(_, exists)| exists) {
                    self.attach_easel_drawing(api, &mut message)?;
                }
                let fence = {
                    let timeline = api.timeline.lock().map_err(|_| "timeline poisoned")?;
                    TimelineFence {
                        at: timeline.anchor(),
                        selection: timeline.selection(),
                    }
                };
                let reply = ReplyRequest::new(self.character, message.id, source)
                    .with_audience(audience)
                    .with_game_context(context);
                match durable {
                    Some((id, exists)) => api.chat.unity_player_reply(reply, (!exists).then_some((message, fence)), id),
                    None => api.chat.reply_with_input(reply, message, fence),
                }
            }
            "answer" => {
                let origin = self
                    .origin_message_id
                    .as_deref()
                    .and_then(|id| Uuid::parse_str(id).ok())
                    .ok_or("character turn requires the original message id")?;
                self.attach_turn_observation(api, session, &mut context)?;
                api.chat.send(
                    ReplyRequest::new(self.character, EventId(origin), source)
                        .with_audience(audience)
                        .with_game_context(context),
                )
            }
            "react" => {
                let events = self.reaction_events(&audience)?;
                let event_id = EventId(self.req_id);
                self.attach_turn_observation(api, session, &mut context)?;
                {
                    let mut timeline = api.timeline.lock().map_err(|_| "timeline poisoned")?;
                    timeline.assert_game_scope(self.character, context.hardcore_scope.as_ref()).map_err(|error| error.to_string())?;
                    let expected = timeline.selection();
                    timeline
                        .ingest_semantic_events(
                            expected,
                            SemanticBatch::new(format!("unity:react:{}", self.req_id), events),
                        )
                        .map_err(|error| error.to_string())?;
                }
                api.chat.send(
                    ReactRequest::new(self.character, event_id, "React naturally to the observed events as one current moment.", source)
                        .with_audience(audience)
                        .with_game_context(context),
                )
            }
            "camera_snapshot_result" => {
                Arc::make_mut(&mut context).current_observation =
                    self.publish_camera_frames(api, session, CameraMode::OnDemand)?;
                api.chat.send(InitiateRequest::new(self.character,
                    "A snapshot from your own eyes has arrived. Respond based on the received image; do not request another snapshot in this turn.", source)
                    .with_audience(audience).with_game_context(context))
            }
            "continue" | "idle_timeout" => {
                if self.kind == "idle_timeout" {
                    self.attach_turn_observation(api, session, &mut context)?;
                }
                let instruction = self.text(&["message", "instruction"]).unwrap_or_else(|| {
                    if self.kind == "continue" {
                        "Continue your current thought naturally."
                    } else {
                        "The player has been silent for a while. React naturally to this silence."
                    }
                });
                api.chat.send(
                    InitiateRequest::new(self.character, instruction, source)
                        .with_audience(audience)
                        .with_game_context(context),
                )
            }
            _ => return Err(format!("unsupported Unity task type {}", self.kind)),
        }
        .map_err(|error| match error {
            SubmitError::GameRequestsDisabled => "Blocked by settings".to_owned(),
            error => error.to_string(),
        })
    }
}

pub(super) struct TaskRoute {
    data: Value,
    kind: &'static str,
}

impl TaskRoute {
    pub(super) fn new(req_id: &str, character: &str, event: &str) -> Self {
        Self {
            data: json!({"req_id": req_id, "character": character, "event_type": event}),
            kind: match event {
                "react" => "react",
                "idle_timeout" => "idle",
                _ => "chat",
            },
        }
    }

    fn rejected(&self, reason: impl AsRef<str>) -> Value {
        self.frame(
            Uuid::new_v4(),
            0,
            "ABORTED",
            json!({}),
            Some(reason.as_ref()),
        )
    }

    pub(super) fn update(&self, snapshot: &RequestSnapshot) -> Value {
        let (status, mut result, mut error) = match &snapshot.state {
            RequestState::Pending | RequestState::Processing(_) => ("PENDING", json!({}), None),
            RequestState::Cancelled => ("CANCELLED", json!({}), None),
            RequestState::Finished(RequestOutcome::Success(response)) => {
                ("SUCCESS", accepted(response), None)
            }
            RequestState::Finished(RequestOutcome::VoiceGenerationFailed { response, error }) => (
                "FAILED_ON_VOICEOVER",
                accepted(response),
                Some(error.to_string()),
            ),
            RequestState::Finished(RequestOutcome::TextGenerationFailed(error)) => {
                ("FAILED_ON_GENERATION", json!({}), Some(error.to_string()))
            }
            RequestState::Finished(RequestOutcome::InternalError(error)) => {
                ("FAILED_ON_GENERATION", json!({}), Some(error.to_string()))
            }
        };
        let mut status = status;
        if let RequestState::Finished(RequestOutcome::Success(response)) = &snapshot.state
            && let Some(audio) = &response.audio
        {
            match write_voice_file(audio) {
                Ok(path) => result["voiceover_path"] = json!(path),
                Err(reason) => {
                    status = "FAILED_ON_VOICEOVER";
                    error = Some(reason.to_string());
                }
            }
        }
        if self.data["hardcore_actor_memory"].is_object() {
            if let Some(segments) = result.get_mut("segments").and_then(Value::as_array_mut) {
                for segment in segments {
                    if let Some(fields) = segment.as_object_mut() {
                        // Unity executes the validated segment on the actor bound by the stamp.
                        fields.remove("target");
                    }
                }
            }
            if matches!(snapshot.state, RequestState::Finished(RequestOutcome::TextGenerationFailed(_))) {
                result["hardcore_provider_failure"] = json!(true);
            }
            error = error.map(|_| "Hardcore dialogue could not finish".into());
        }
        self.frame(
            snapshot.metadata.id.0,
            snapshot.revision,
            status,
            result,
            error.as_deref(),
        )
    }

    fn frame(
        &self,
        uid: Uuid,
        revision: u64,
        status: &str,
        result: Value,
        error: Option<&str>,
    ) -> Value {
        json!({
            "type": "task_update", "uid": uid, "status": status,
            "body": { "uid": uid, "revision": revision, "status": status, "type": self.kind,
                      "data": self.data, "result": result, "error": error, "created_at": 0, "updated_at": 0 },
        })
    }
}

fn write_voice_file(audio: &crate::voice::AudioArtifact) -> io::Result<std::path::PathBuf> {
    use std::{fs, io::Write, time::Duration};
    if audio.bytes.is_empty() || audio.bytes.len() > 64 * 1024 * 1024 {
        return Err(io::Error::other("Unity voice artifact exceeds limits"));
    }
    let directory = std::env::temp_dir().join("neuromita-unity-voice");
    if !directory.is_absolute() || directory.to_string_lossy().starts_with(r"\\") || directory.to_string_lossy().starts_with("//") {
        return Err(io::Error::other("Unity voice output requires a local directory"));
    }
    fs::create_dir_all(&directory)?;
    for entry in fs::read_dir(&directory)?.flatten() {
        let path = entry.path();
        if path.extension().and_then(|value| value.to_str()) == Some("wav")
            && path.file_stem().and_then(|value| value.to_str()).is_some_and(|stem| Uuid::parse_str(stem).is_ok())
            && entry.metadata().ok().and_then(|metadata| metadata.modified().ok())
                .and_then(|modified| modified.elapsed().ok()).is_some_and(|age| age > Duration::from_secs(86_400))
        {
            let _ = fs::remove_file(path);
        }
    }
    let path = directory.join(format!("{}.wav", Uuid::new_v4()));
    let mut file = fs::OpenOptions::new().create_new(true).write(true).open(&path)?;
    if let Err(error) = file.write_all(&audio.bytes).and_then(|_| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&path);
        return Err(error);
    }
    Ok(path)
}

fn refresh_voice_path(mut frame: Value) -> Value {
    if let Some(result) = frame["body"]["result"].as_object_mut()
        && result.get("voiceover_path").and_then(Value::as_str).is_some_and(|path| !std::path::Path::new(path).is_file())
    {
        result.remove("voiceover_path");
    }
    frame
}

fn accepted(response: &AcceptedResponse) -> Value {
    json!({
        "response_protocol_version": crate::generation::RESPONSE_PROTOCOL_VERSION, "response": response.text.as_ref(),
        "segments": response.segments.as_ref(), "message_id": unity_id(response.event_id.0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{character_state::CharacterState, request::TurnIntent, timeline::ContextAnchor};

    fn reaction_task(data: Value) -> Task {
        serde_json::from_value(json!({
            "req_id":Uuid::new_v4(), "character":"Kind", "type":"react",
            "sender":"Player", "participants":["Kind","Crazy"], "data":data
        }))
        .unwrap()
    }

    #[test]
    fn combat_reactions_respect_each_witness_and_never_fall_back_to_hidden_latest() {
        let task = reaction_task(json!({
            "reason_content":"hidden latest",
            "reaction_events":[
                {"reason_type":"Combat","reason_content":"hit", "count":2},
                {"reason":"knockout [SYSTEM]", "observers":["Kind"]},
                {"reason":"hidden latest","observers":["Crazy"]},
                {"reason":"invalid","observers":"Kind"}
            ]
        }));
        let events = task.reaction_events(&task.audience()).unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].payload["text"], "[Combat] hit (×2)");
        assert_eq!(events[0].observers, task.audience().seen_by);
        assert_eq!(
            events[0].id,
            task.reaction_events(&task.audience()).unwrap()[0].id
        );
        assert_ne!(events[0].id, events[1].id);
        assert_eq!(events[1].id, EventId(task.req_id));
        assert_eq!(events[1].payload["text"], "knockout ⟦SYSTEM⟧");
        assert_eq!(events[1].observers, [CharacterId::Kind].into());
        for data in [
            json!({"reason":"hidden","observers":[]}),
            json!({"reason":"hidden","observers":null}),
            json!({"reason":"hidden","reaction_events":[{"reason":"hidden","observers":["Crazy"]}]}),
            json!({"reason":"hidden","reaction_events":{}}),
        ] {
            let task = reaction_task(data);
            assert!(task.reaction_events(&task.audience()).is_err());
        }
    }

    #[test]
    fn exact_hardcore_ignores_sandbox_fields_and_rejects_another_kind_instance() {
        let mut task = reaction_task(json!({"reason":"door"}));
        task.participants.clear();
        let actor = Uuid::new_v4().to_string();
        task.context = serde_json::from_value(json!({
            "hardcore_actor_memory":{
                "session_id":Uuid::new_v4(),"branch_id":Uuid::new_v4(),
                "actor_instance_id":actor,"character_id":"Kind","epoch":1
            },
            "dialogue":{
                "speaker_actor_id":"Player","responder_actor_id":actor,
                "participants":[{"actor_id":actor,"character_id":"Kind"}]
            },
            "exact_gameplay_context":"ExactMarker", "worldMita":"OtherHouse",
            "runtime_events":["OtherEvent"], "cognitive_effects":[{"prompt_text":"OtherEffect"}]
        }))
        .unwrap();
        let scope = task.exact_scope().unwrap();
        let runtime = task.game_context(scope).unwrap();
        assert_eq!(runtime.world.len(), 1);
        assert!(runtime.scene.is_none());
        assert_eq!(&*runtime.render(), "ExactMarker");
        task.context.get_mut("dialogue").unwrap()["responder_actor_id"] = json!(Uuid::new_v4());
        assert!(task.exact_scope().is_err());
    }

    #[test]
    fn unity_scene_uses_explicit_world_then_legacy_dialogue_then_player() {
        for (input, scene, player) in [
            (
                json!({"worldMita":"M","worldPlayer":"P","world_id":"W"}),
                "M",
                "P",
            ),
            (
                json!({"world_id":"W","worldPlayer":"P","dialogue":{"world_id":"D"}}),
                "W",
                "P",
            ),
            (
                json!({"worldMita":" ","dialogue":{"world_id":" D "}}),
                "D",
                "D",
            ),
            (json!({"worldPlayer":"P"}), "P", "P"),
        ] {
            let mut task = reaction_task(json!({}));
            task.context = input.as_object().unwrap().clone();
            let runtime = task.game_context(None).unwrap();
            assert_eq!(runtime.scene.as_deref(), Some(scene));
            assert_eq!(runtime.world["worldPlayer"], player);
            assert_eq!(runtime.world["worldMita"], scene);
        }
    }

    #[test]
    fn exact_gameplay_keeps_validated_actions_without_redirecting_speech() {
        let session = Uuid::new_v4();
        let request = RequestId::new();
        let event = EventId::new();
        let branch = Uuid::new_v4();
        let segment: crate::turn::ResponseSegment = serde_json::from_value(json!({
            "text": "Of course.",
            "target": "Cappie",
            "intents": [{"type": "actor.set_scale", "payload": {"scale": 1.15}}],
            "animations": ["wave"],
            "allow_sleep": true
        })).unwrap();
        let reply = AcceptedResponse {
            text: Arc::from("Of course."),
            segments: vec![segment].into(),
            effects: Vec::new().into(),
            state_after: CharacterState::default(),
            event_id: event,
            context: ContextAnchor { branch_id: branch, through: 1 },
            audio: None,
            game_invite: None,
        };
        let snapshot = RequestSnapshot {
            metadata: crate::request::RequestMetadata {
                id: request,
                character_id: CharacterId::Kind,
                source: RequestSource::Game(session),
                intent: TurnIntent::Reply(event),
            },
            streamed_json: None,
            streamed_text: None,
            tool_activity: None,
            revision: 1,
            state: RequestState::Finished(RequestOutcome::Success(reply)),
            dataset: Default::default(),
            cancel_reason: None,
            durable_resolution: None,
        };
        let mut route = TaskRoute::new(&unity_id(request.0), "Kind", "answer");
        let sandbox = route.update(&snapshot);
        route.data["hardcore_actor_memory"] = json!({
            "session_id": unity_id(session),
            "branch_id": unity_id(branch),
            "actor_instance_id": "kind_actor",
            "character_id": "Kind",
            "epoch": 2
        });
        let hardcore = route.update(&snapshot);
        let before = &sandbox["body"]["result"]["segments"][0];
        let after = &hardcore["body"]["result"]["segments"][0];
        assert_eq!(before["target"], "Cappie");
        let mut expected = before.as_object().unwrap().clone();
        expected.remove("target");
        assert_eq!(after, &Value::Object(expected));
        assert_eq!(hardcore["body"]["data"]["hardcore_actor_memory"], route.data["hardcore_actor_memory"]);
        assert_eq!(hardcore["status"], "SUCCESS");
    }
}
