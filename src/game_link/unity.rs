//! Adapter for the Unity consolidated wire format. Core still owns request
//! admission, response validation, history and the active Timeline.
use super::{ConnectionLease, GameLinkConfig, GameLinkServices, SessionProtocol, error};
use crate::{
    character::{AcceptedResponse, CharacterId},
    game_context::{GameExecutor, GameRuntimeContext, GameSkills, HardcoreTurnScope},
    identity::{EventId, RequestId},
    relationships::LapRestRole,
    request::{
        InitiateRequest, ReactRequest, ReplyRequest, RequestHandle, RequestOutcome,
        RequestSnapshot, RequestSource, RequestState, SubmitError, TimelineFence, TurnIntent,
    },
    settings::{CaptureSettings, GameLinkSettings, SectionKey, SettingsOwner, SettingsSnapshot},
    timeline::{
        SessionCommand,
        camera_observation::{CameraFrame, CameraMode, CameraObservation},
        conversation::{ConversationAudience, ConversationMessage, ConversationSpeaker},
        domain::{EventKind, RequestEvidence, TimelineError, TimelineMessagePart},
        ingress::{SemanticBatch, SemanticEvent},
        tv_observation::TvObservation,
    },
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{
    io,
    sync::{Arc, Mutex},
};
use tokio::sync::mpsc;
use uuid::Uuid;

mod cartridge;
mod cartridge_link;
mod cartridge_runtime;
mod delivery;
mod directives;
mod voice_file;
pub(super) use voice_file::VoiceFile;
mod runtime_events;
mod service;
pub(super) use delivery::{Hub, OutputGuard};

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
        sandbox_retry: Option<RetryConfirmation>,
    },
    RetryHardcore {
        req_id: String,
        failed: Uuid,
        hardcore_actor_memory: HardcoreTurnScope,
    },
    RetryCartridge {
        req_id: String,
        failed: Uuid,
        insertion: String,
    },
    GetSettings {},
    GetTaskStatus {
        task_uid: Uuid,
    },
    GetMusicBeats(super::unity_music::Request),
    Timeline {
        req_id: String,
        protocol_version: u64,
        command: String,
    },
    CreateTask(Task),
    ActionReceipt {
        character: CharacterId,
        data: ActionReceiptData,
    },
    SpeechState {
        active: bool,
        character: String,
    },
    AsrPttState {
        active: bool,
        session_id: String,
        generation: u64,
        cancelled: bool,
    },
}

#[derive(Deserialize)]
struct RetryConfirmation {
    original_task: Option<Value>,
    origin: Uuid,
    failed: Uuid,
    req_id: String,
}

#[derive(Deserialize)]
struct ActionReceiptData {
    turn_uid: Uuid,
    receipts: Vec<Value>,
}

#[derive(Debug, Deserialize)]
struct Task {
    #[serde(deserialize_with = "request_key")]
    req_id: Uuid,
    #[serde(rename = "type")]
    kind: String,
    character: CharacterId,
    sender: String,
    #[serde(default)]
    interim_tool_speech: bool,
    #[serde(default)]
    participants: Vec<String>,
    #[serde(default)]
    origin_message_id: Option<String>,
    #[serde(default)]
    data: Map<String, Value>,
    #[serde(default)]
    context: Map<String, Value>,
    #[serde(skip)]
    directives: directives::TurnDirectives,
}

// Python also accepts opaque string request IDs. Keep their wire spelling
// in the task and use a stable, namespaced key for Timeline event identity.
fn request_key<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Uuid, D::Error> {
    let value = String::deserialize(input)?;
    if value.trim().is_empty() {
        return Err(serde::de::Error::custom("empty game request ID"));
    }
    Ok(request_identity(&value))
}

fn request_identity(value: &str) -> Uuid {
    Uuid::parse_str(value).unwrap_or_else(|_| {
        let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
        digest.update(b"unity:create_task:");
        digest.update(value.as_bytes());
        let mut bytes = [0; 16];
        bytes.copy_from_slice(&digest.finish().as_ref()[..16]);
        Uuid::from_bytes(bytes)
    })
}

fn unity_id(id: Uuid) -> String {
    id.simple().to_string()
}

#[derive(Default)]
pub(super) struct Connection {
    role: Option<SessionProtocol>,
    directives: directives::Queue,
    speech: super::unity_speech::ManualCapture,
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
        let hello = wire["action"] == "hello";
        if wire["context"].get("desktop_mode") == Some(&Value::Bool(true))
            || wire.get("client_role").is_some_and(|role| {
                if hello {
                    !matches!(role.as_str(), Some("game" | "observer"))
                } else {
                    role != self.role_name()
                }
            })
        {
            return send(
                tx,
                error(None, "invalid_role", "Unity connection role mismatch"),
            )
            .await;
        }
        let hub = &lease.sessions.2;
        // Cartridge names are dynamic and must never pass through CharacterId.
        match cartridge_runtime::Turn::decode(&wire) {
            Ok(None) => {}
            Ok(Some(turn)) => {
                let mut route = TaskRoute::new(&wire["req_id"], &turn.character, &turn.event);
                let result = hub.admit(
                    lease,
                    api,
                    config,
                    delivery::Submission::Cartridge(turn),
                    wire,
                    &mut route,
                );
                return match result {
                    Ok(()) => Ok(()),
                    Err(reason) => send(tx, route.rejected(reason)).await,
                };
            }
            Err(reason) => {
                let id = match &wire["req_id"] {
                    value @ (Value::String(_) | Value::Number(_)) => value,
                    _ => &Value::Null,
                };
                let route = TaskRoute::new(
                    id,
                    wire["character"].as_str().unwrap_or_default(),
                    wire["type"].as_str().unwrap_or_default(),
                );
                return send(tx, route.rejected(reason)).await;
            }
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
            Command::Hello {
                client_role,
                sandbox_retry,
            } => {
                let session = match lease.session {
                    Some(session) => session,
                    None => {
                        let protocol = if client_role == "game" {
                            SessionProtocol::Unity
                        } else {
                            SessionProtocol::Observer
                        };
                        let Ok((session, _)) = lease.sessions.create(
                            lease.connection,
                            tx.clone(),
                            lease.stop.clone(),
                            config.max_sessions,
                            config.disconnected_session_ttl,
                            protocol,
                        ) else {
                            return send(
                                tx,
                                error(None, "ownership_denied", "game session capacity reached"),
                            )
                            .await;
                        };
                        self.role = Some(protocol);
                        lease.session = Some(session);
                        if protocol == SessionProtocol::Unity {
                            hub.connect(lease, session, tx, api);
                        }
                        session
                    }
                };
                let modes = api.prompt_modes.current();
                send(
                    tx,
                    json!({
                        "type": "hello_ack", "protocol_version": PROTOCOL_VERSION,
                        "prompt_revision": modes.revision,
                        "personal_relationships": modes.personal,
                        "session_id": unity_id(session), "client_role": self.role_name(),
                        "owns_player_input": hub.owns(lease.connection),
                        "local_install_discovery": cfg!(windows) && hub.owns(lease.connection),
                        "cartridge_protocol_version": cartridge::CartridgeSession::PROTOCOL_VERSION,
                        "scene_directives_version": 1,
                        "relationship_version": 1,
                        "relationship_sync_version": 1,
                        "relationship_clock_version": 1,
                        "relationship_social_version": 1,
                        "relationship_hardcore_version": 1,
                        "novel_protocol_version": crate::game_context::novel::VERSION,
                    }),
                )
                .await?;
                if self.role == Some(SessionProtocol::Unity) {
                    let snapshot = api.settings.snapshot_all().map_err(io::Error::other)?;
                    send(tx, settings_frame(&snapshot)).await?;
                    if client_role == "game"
                        && let Some(proof) = sandbox_retry
                    {
                        hub.resume_retry(lease.connection, api, config, proof);
                    }
                }
                Ok(())
            }
            Command::GetTaskStatus { task_uid } => {
                let response = hub.status(lease.connection, task_uid, api);
                send(tx, response).await
            }
            Command::GetMusicBeats(request) => {
                if lease.session.is_some() && !hub.owns(lease.connection) {
                    return send(
                        tx,
                        error(None, "ownership_denied", "game input owner required"),
                    )
                    .await;
                }
                super::unity_music::handle(request, beats, lease, tx).await
            }
            Command::RetryHardcore {
                req_id,
                failed,
                hardcore_actor_memory,
            } => {
                match hub.retry_hardcore(
                    lease.connection,
                    api,
                    &req_id,
                    failed,
                    &hardcore_actor_memory,
                ) {
                    Ok(()) => Ok(()),
                    Err(_) => send(
                        tx,
                        json!({"type":"hardcore_retry_rejected","req_id":req_id,"failed":failed}),
                    )
                    .await,
                }
            }
            Command::RetryCartridge {
                req_id,
                failed,
                insertion,
            } => match hub.retry_cartridge(lease.connection, api, &req_id, failed, &insertion) {
                Ok(()) => Ok(()),
                Err(reason) => {
                    send(
                        tx,
                        json!({"type":"cartridge_retry_rejected",
                        "req_id":req_id,"failed":failed,"reason":reason}),
                    )
                    .await
                }
            },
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
                } else if command == "player_access" {
                    hub.write(lease.connection, || {
                        if !api.prompt_modes.current().allows_access(&wire) {
                            return Err(TimelineError::Invalid(
                                "prompt does not enable personal relationships",
                            ));
                        }
                        api.timeline
                            .lock()
                            .map_err(|_| TimelineError::Storage("timeline poisoned".into()))?
                            .player_access_command(&wire)
                    })
                } else if matches!(
                    command.as_str(),
                    "unity_observations" | "sandbox_observations"
                ) && directives::contains_reserved_order(&wire)
                {
                    Err(TimelineError::Invalid(
                        "reserved directive in Unity observation",
                    ))
                } else {
                    let mut wire = wire;
                    if matches!(command.as_str(), "prepare" | "reconnect") {
                        directives::redact_checkpoint(&mut wire);
                    }
                    match SessionCommand::decode(&command, wire) {
                        Ok(command) if command.read_only() => timeline_command(api, command),
                        decoded => hub.write(lease.connection, || timeline_command(api, decoded?)),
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
            Command::CreateTask(mut task) => {
                let mut route = TaskRoute::new(
                    wire["req_id"].as_str().expect("decoded task id"),
                    task.character.as_str(),
                    &task.kind,
                );
                // Validate the wire text before directive redaction can change it.
                if let Err(reason) = task.player_interaction_ask() {
                    return send(tx, route.rejected(reason)).await;
                }
                let selected =
                    self.directives
                        .prepare(&mut task, &mut route, hub, lease.connection, api);
                let result = hub.admit(
                    lease,
                    api,
                    config,
                    delivery::Submission::Actor(task),
                    wire,
                    &mut route,
                );
                match result {
                    Ok(()) => {
                        self.directives.commit(&selected);
                        Ok(())
                    }
                    Err(reason) => send(tx, route.rejected(reason)).await,
                }
            }
            Command::ActionReceipt { character, data } => {
                let result = hub.receipt(lease.connection, api, character, data);
                send(
                    tx,
                    result.unwrap_or_else(|reason| error(None, "action_receipt_rejected", reason)),
                )
                .await
            }
            Command::AsrPttState {
                active,
                session_id,
                generation,
                cancelled,
            } => {
                let Some(input) = hub.input(lease.connection) else {
                    return send(
                        tx,
                        error(None, "ownership_denied", "game input owner required"),
                    )
                    .await;
                };
                let Some(action) = super::unity_speech::HoldAction::from_wire(active, cancelled)
                    .filter(|_| {
                        lease
                            .session
                            .is_some_and(|session| unity_id(session) == session_id)
                    })
                else {
                    return send(
                        tx,
                        error(
                            None,
                            "invalid_capture",
                            "invalid Unity speech session or state",
                        ),
                    )
                    .await;
                };
                self.speech
                    .command(
                        &api.speech_capture,
                        tx,
                        &input,
                        session_id,
                        generation,
                        action,
                    )
                    .await;
                Ok(())
            }
            Command::SpeechState { active, character } => {
                if !hub.speaking(lease.connection, active) {
                    return send(
                        tx,
                        error(None, "ownership_denied", "game input owner required"),
                    )
                    .await;
                }
                tracing::trace!(active, %character, "Unity speech state");
                Ok(())
            }
        }
    }

    fn role_name(&self) -> &'static str {
        match self.role {
            Some(SessionProtocol::Unity) => "game",
            Some(SessionProtocol::Observer) => "observer",
            _ => "",
        }
    }
}

fn record_action_receipts(
    api: &GameLinkServices,
    character: CharacterId,
    data: ActionReceiptData,
) -> Result<Value, TimelineError> {
    let mut timeline = api
        .timeline
        .lock()
        .map_err(|_| TimelineError::Storage("timeline poisoned".into()))?;
    timeline.assert_sandbox_write()?;
    let received = data.receipts.len();
    let mut stored = 0;
    let mut invalid = 0;
    for item in data.receipts.into_iter().take(64) {
        let segment = item["segment"].as_u64().filter(|value| *value <= 255);
        let index = item["index"].as_u64().filter(|value| *value <= 255);
        let sequence = item["seq"].as_u64();
        let field = item["field"].as_str().filter(|value| {
            !value.is_empty()
                && value.len() <= 32
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        });
        let status = item["status"].as_str().filter(|value| {
            matches!(
                *value,
                "started"
                    | "queued"
                    | "failed"
                    | "rejected"
                    | "cancelled"
                    | "applied"
                    | "completed"
                    | "skipped"
            )
        });
        let (Some(segment), Some(index), Some(sequence), Some(field), Some(status)) =
            (segment, index, sequence, field, status)
        else {
            invalid += 1;
            continue;
        };
        let detail = item["detail"]
            .as_str()
            .unwrap_or_default()
            .chars()
            .take(200)
            .collect::<String>();
        let receipt = json!({"segment": segment, "index": index, "seq": sequence, "field": field, "status": status, "detail": detail, "turn_uid": data.turn_uid});
        stored += usize::from(timeline.record_unity_action_receipt(
            character,
            RequestId(data.turn_uid),
            receipt,
        )?);
    }
    Ok(
        json!({"type":"action_receipt_ack", "turn_uid": data.turn_uid, "stored": stored, "received": received,
        "truncated": received.saturating_sub(64), "invalid": invalid}),
    )
}

enum PlayerRecovery {
    Submit { input_exists: bool },
    Running(RequestHandle),
    Terminal(Value),
}

fn finish_player_task(
    timeline: &Mutex<crate::timeline::SessionTimeline>,
    id: RequestId,
    frame: &Value,
) -> Result<(), TimelineError> {
    timeline
        .lock()
        .map_err(|_| TimelineError::Storage("timeline poisoned".into()))?
        .finish_unity_player_task(id, frame)
}

fn player_fingerprint(wire: &Value) -> Result<String, String> {
    let fingerprint = ring::digest::digest(
        &ring::digest::SHA256,
        &serde_json::to_vec(wire).map_err(|error| error.to_string())?,
    );
    let fingerprint = fingerprint
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    Ok(fingerprint)
}

fn recover_player_task(
    api: &GameLinkServices,
    task: &Task,
    wire: &Value,
    route: &TaskRoute,
    intent: TurnIntent,
) -> Result<PlayerRecovery, String> {
    let id = RequestId(task.req_id);
    let fingerprint = player_fingerprint(wire)?;
    let active = api
        .chat
        .active_request(id)
        .map_err(|error| error.to_string())?;
    let timeline = api.timeline.lock().map_err(|_| "timeline poisoned")?;
    if let Some(frame) = timeline
        .unity_player_task(id, task.character, &fingerprint)
        .map_err(|error| error.to_string())?
    {
        let mut frame = frame;
        if let Some(fields) = frame.as_object_mut() {
            fields.remove("_retry_checkpoint");
        }
        return Ok(PlayerRecovery::Terminal(frame));
    }
    if let Some(handle) = active {
        if handle.snapshot().metadata.character_id != task.character
            || handle.snapshot().metadata.intent != intent
        {
            return Err("task request identity belongs to another character".into());
        }
        return Ok(PlayerRecovery::Running(handle));
    }
    let evidence = timeline
        .request_evidence_at(task.character, id, timeline.anchor())
        .map_err(|error| error.to_string())?;
    match evidence {
        RequestEvidence::NoRecord => Ok(PlayerRecovery::Submit {
            input_exists: false,
        }),
        RequestEvidence::PlayerInput(fact) if intent == TurnIntent::Reply(fact.draft.id) => {
            Ok(PlayerRecovery::Submit { input_exists: true })
        }
        RequestEvidence::AcceptedReply(fact) => {
            let stats = timeline
                .behaviors_after_replies(&[(task.character, &fact)])
                .map_err(|error| error.to_string())?;
            let frame = recovered_reply(stats[0], route, id, &fact)?;
            timeline
                .finish_unity_player_task(id, &frame)
                .map_err(|error| error.to_string())?;
            Ok(PlayerRecovery::Terminal(frame))
        }
        _ => Err("task request identity belongs to another input".into()),
    }
}

fn recovered_reply(
    stats: crate::character_state::CharacterBehavior,
    route: &TaskRoute,
    id: RequestId,
    fact: &crate::timeline::domain::TimelineFact,
) -> Result<Value, String> {
    // The canonical commit can survive an interrupted Unity delivery. Its
    // dialogue is recoverable; commands of uncertain execution are never replayed.
    let segments = fact
        .draft
        .payload
        .get("content")
        .ok_or("accepted reply has no content")?;
    let text = crate::timeline::conversation::spoken_text(segments)
        .ok_or("accepted reply has invalid content")?;
    let uid = fact.draft.payload["request_id"]
        .as_str()
        .and_then(|value| Uuid::parse_str(value).ok())
        .unwrap_or(id.0);
    let mut frame = route.frame(
        uid,
        1,
        "SUCCESS",
        json!({
            "response_protocol_version": crate::generation::RESPONSE_PROTOCOL_VERSION,
            "response": text, "segments": segments, "message_id": unity_id(fact.draft.id.0),
        }),
        None,
    );
    frame["body"]["data"]["character_stats"] = json!(stats);
    Ok(frame)
}

/// Resolve committed replies before session admission is exposed or a pending
/// world transition can gate normal game requests. Never dispatch a provider.
pub(crate) fn recover_committed_deliveries(
    timeline: &crate::timeline::SessionTimeline,
) -> Result<(), TimelineError> {
    let pending = timeline.pending_unity_player_replies()?;
    let targets = pending
        .iter()
        .map(|(_, actor, fact)| (*actor, fact))
        .collect::<Vec<_>>();
    let snapshots = timeline.behaviors_after_replies(&targets)?;
    for ((request, character, fact), stats) in pending.into_iter().zip(snapshots) {
        let route = TaskRoute::new(unity_id(request), character.as_str(), "answer");
        let frame = recovered_reply(stats, &route, RequestId(request), &fact)
            .map_err(TimelineError::Storage)?;
        timeline.finish_unity_player_task(RequestId(request), &frame)?;
    }
    // Only after committed replies have receipts can a remaining claim be
    // classified as interrupted. A transport duplicate must never spend it again.
    for (request, character, attempt) in timeline.interrupted_unity_retries()? {
        let route = TaskRoute::new(unity_id(request), character.as_str(), "answer");
        let frame = route.frame(
            attempt,
            1,
            "CANCELLED",
            json!({}),
            Some("Unity retry interrupted by restart"),
        );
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
            "GM_ON": snapshot.values.dialogue.game_master_enabled,
            "GM_REPEAT": snapshot.values.dialogue.game_master_repeat,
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
            "MIC_INSTANT_SENT": asr.auto_send_delay().is_some(),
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
    command: SessionCommand,
) -> Result<Value, TimelineError> {
    let readiness = command.readiness();
    let mut result = api
        .timeline
        .lock()
        .map_err(|_| TimelineError::Storage("timeline poisoned".into()))?
        .apply_session(command)?;
    if readiness {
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

#[derive(Clone, Copy)]
enum VisualContent {
    Images,
    Metadata,
}

struct VisualAccess<'a> {
    owner: &'a SettingsOwner,
    initial: Arc<SettingsSnapshot>,
}

impl<'a> VisualAccess<'a> {
    fn begin(owner: &'a SettingsOwner) -> Result<Self, String> {
        let initial = owner.snapshot_all().map_err(|error| error.to_string())?;
        let link = &initial.values.game_link;
        if !link.enabled || link.ignore_requests {
            return Err("Blocked by settings".into());
        }
        Ok(Self { owner, initial })
    }

    fn capture(&self) -> &CaptureSettings {
        &self.initial.values.capture
    }

    fn current(&self, content: VisualContent) -> bool {
        let link = SectionKey::of::<GameLinkSettings>();
        let revision = self.initial.revision;
        match content {
            VisualContent::Images => {
                self.capture().game_images_allowed
                    && self
                        .owner
                        .check_sections_since(
                            revision,
                            &[link, SectionKey::of::<CaptureSettings>()],
                        )
                        .is_ok()
            }
            VisualContent::Metadata => self.owner.check_sections_since(revision, &[link]).is_ok(),
        }
    }
}

struct InteractionAsk<'a> {
    action: &'a str,
    lap_role: Option<LapRestRole>,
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

    fn response_audience(&self, speaker: Option<&str>) -> ConversationAudience {
        let mut audience = self.audience();
        audience.targets.clear();
        let target = match speaker {
            Some(id) if id.eq_ignore_ascii_case("player") => Some(ConversationSpeaker::Player),
            Some(id) => CharacterId::parse(id)
                .filter(|&id| id != self.character)
                .map(ConversationSpeaker::Character),
            None => None,
        };
        if let Some(target) = target {
            audience.targets.insert(target);
            audience.participants.insert(target);
        }
        audience
    }

    fn exact_scope(&self) -> Result<Option<HardcoreTurnScope>, String> {
        let Some(stamp) = self.context.get("hardcore_actor_memory") else {
            return Ok(None);
        };
        if self.interim_tool_speech {
            return Err("Hardcore tasks cannot request interim speech".into());
        }
        let scope = HardcoreTurnScope::deserialize(stamp)
            .map_err(|_| "invalid exact Hardcore actor scope")?;
        let dialogue = self
            .context
            .get("dialogue")
            .ok_or("missing exact Hardcore recipient")?;
        let participants = dialogue["participants"]
            .as_array()
            .ok_or("missing exact Hardcore participant")?;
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
            || self
                .context
                .get("image_base64_list")
                .is_some_and(|images| images.as_array().is_none_or(|images| !images.is_empty()))
            || self
                .context
                .get("exact_gameplay_context")
                .and_then(Value::as_str)
                .is_none_or(|value| value.trim().is_empty() || value.chars().count() > 131_072)
        {
            return Err("Hardcore dialogue does not match the exact recipient".into());
        }
        Ok(Some(scope))
    }

    fn worlds(&self) -> (Option<&str>, Option<&str>) {
        fn name(value: &Value) -> Option<&str> {
            value.as_str().map(str::trim).filter(|s| !s.is_empty())
        }
        let legacy = self
            .context
            .get("world_id")
            .and_then(name)
            .or_else(|| name(self.context.get("dialogue")?.get("world_id")?));
        let player = self.context.get("worldPlayer").and_then(name).or(legacy);
        let scene = self
            .context
            .get("worldMita")
            .and_then(name)
            .or(legacy)
            .or(player);
        (player, scene)
    }

    fn player_gift_token(&self) -> Result<Option<&str>, String> {
        let Some(id) = self.data.get("player_gift_offer_id") else {
            return Ok(None);
        };
        if self.character.runtime_profile().visual_novel
            || self.kind != "react"
            || self.sender != "Player"
            || self.origin_message_id.is_some()
            || self.data.contains_key("message")
            || self.data.contains_key("reaction_events")
            || self.text(&["reason_type"]) != Some("PlayerItemOffer")
            || self.text(&["reason_content"]).is_none()
            || self
                .text(&["observer_character_id"])
                .and_then(CharacterId::parse)
                != Some(self.character)
            || !crate::game_context::unity_prompt::visible_to(&self.data, self.character)
            || self
                .participants
                .iter()
                .any(|id| CharacterId::parse(id) != Some(self.character))
        {
            return Err("player gift requires a private item offer reaction".into());
        }
        let token = id
            .as_str()
            .filter(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or("invalid player gift token")?;
        Ok(Some(token))
    }

    fn context_v1(&self, key: &str) -> bool {
        self.context.get(key).and_then(Value::as_u64) == Some(1)
    }

    fn player_interaction_ask(&self) -> Result<Option<InteractionAsk<'_>>, String> {
        const REASON: &str = "PlayerInteractionRequest";
        let field = |key: &str| self.data.get(key).and_then(Value::as_str);
        let social = self
            .context
            .get("relationship_social")
            .and_then(|v| v.get("ask"));
        if !self.data.contains_key("relationship_ask")
            && !self.data.contains_key("lap_rest_role")
            && self.text(&["reason_type"]) != Some(REASON)
            && social.is_none_or(Value::is_null)
        {
            return Ok(None);
        }
        let action = field("relationship_ask")
            .filter(|id| crate::relationships::player_action(id))
            .ok_or("invalid player interaction id")?;
        let reason = format!("The player requests permission for {action}.");
        if self.kind != "react"
            || self.sender != "Player"
            || self.character == CharacterId::GameMaster
            || self.character.runtime_profile().visual_novel
            || self.origin_message_id.is_some()
            || self.interim_tool_speech
            || self.participants.len() > 1
            || self
                .participants
                .iter()
                .any(|id| id != self.character.as_str())
            || field("observer_character_id") != Some(self.character.as_str())
            || field("reason_type") != Some(REASON)
            || field("reason_content") != Some(reason.as_str())
            || field("react_level") != Some("Answer")
            || self.data.keys().any(|key| {
                !matches!(
                    key.as_str(),
                    "relationship_ask"
                        | "lap_rest_role"
                        | "observer_character_id"
                        | "reason_type"
                        | "reason_content"
                        | "react_level"
                )
            })
            || social.and_then(Value::as_str) != Some(action)
            || !self.context_v1("relationship_version")
            || (self.exact_scope()?.is_some() && !self.context_v1("relationship_hardcore_version"))
        {
            return Err("invalid private player interaction request".into());
        }
        let lap_role = match self.data.get("lap_rest_role") {
            None if LapRestRole::for_permission(action).is_some() => {
                return Err("missing lap_rest_role".into());
            }
            None => None,
            Some(value) => Some(
                LapRestRole::from_payload(action, value)
                    .ok_or("invalid lap_rest_role or action")?,
            ),
        };
        Ok(Some(InteractionAsk { action, lap_role }))
    }

    fn sandbox_input(&self) -> Result<Option<TurnIntent>, String> {
        let cause = EventId(self.req_id);
        if self.player_interaction_ask()?.is_some() || self.player_gift_token()?.is_some() {
            Ok(Some(TurnIntent::React(cause)))
        } else {
            Ok(self.is_player_reply().then_some(TurnIntent::Reply(cause)))
        }
    }

    fn reaction_request(
        &self,
        source: RequestSource,
        audience: ConversationAudience,
        context: Arc<GameRuntimeContext>,
    ) -> ReactRequest {
        ReactRequest::new(
            self.character,
            EventId(self.req_id),
            "React naturally to the observed events as one current moment.",
            source,
        )
        .with_audience(audience)
        .with_game_context(context)
    }

    fn game_context(
        &self,
        scope: Option<HardcoreTurnScope>,
    ) -> Result<Arc<GameRuntimeContext>, String> {
        let interaction_ask = self.player_interaction_ask()?;
        if self.character.runtime_profile().visual_novel {
            let novel = crate::game_context::novel::scene_state(self.context.get("novel"))
                .map_err(str::to_owned)?;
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
        if let Some(token) = self.player_gift_token()? {
            world.insert("player_gift_offer_id".into(), Value::from(token));
        }
        let scene = if scope.is_some() {
            world.insert(
                "exact_gameplay_context".into(),
                self.context["exact_gameplay_context"].clone(),
            );
            for key in ["exact_section_bytes_v1", "exact_section_bytes_v2"] {
                if let Some(lengths) = self.context.get(key) {
                    world.insert(key.into(), lengths.clone());
                }
            }
            None
        } else {
            let (player, scene) = self.worlds();
            if let Some(player) = player {
                world.insert("worldPlayer".into(), Value::from(player));
            }
            if let Some(scene) = scene {
                world.insert("worldMita".into(), Value::from(scene));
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
                "game_day",
                "game_minute",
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
            scene.map(str::to_owned)
        };
        let valid_scope = scope.is_none() || self.context_v1("relationship_hardcore_version");
        let relationships = valid_scope
            && ((self.kind == "answer" && self.is_player_reply()) || interaction_ask.is_some())
            && self.context_v1("relationship_version");
        let relationship_time_ms = if relationships {
            self.context
                .get("relationship_time_ms")
                .map(|v| {
                    v.as_u64()
                        .filter(|ms| *ms <= i64::MAX as u64)
                        .ok_or("invalid relationship clock")
                })
                .transpose()?
        } else {
            None
        };
        let mut relationship_social = if relationships {
            self.context
                .get("relationship_social")
                .map(crate::relationships::SocialInput::deserialize)
                .transpose()
                .map_err(|_| "invalid social input")?
                .unwrap_or_default()
        } else {
            Default::default()
        };
        relationship_social.lap_role = interaction_ask.and_then(|ask| ask.lap_role);
        if !relationship_social.validate(self.character, scope.as_ref()) {
            return Err("invalid social participants".into());
        }
        let context = GameRuntimeContext {
            revision: 1,
            relationship_social,
            relationship_time_ms,
            qualitative_relationships: self.character != CharacterId::GameMaster
                && valid_scope
                && (relationships
                    || self
                        .context
                        .get("relationship_mode")
                        .and_then(Value::as_u64)
                        == Some(1)),
            scene_directives: if scope.is_none() {
                self.directives
                    .for_turn(self.req_id, self.character, scene.as_deref())
            } else {
                None
            },
            scene,
            world,
            capabilities: if relationships {
                vec![crate::relationships::CAPABILITY.to_owned()]
            } else {
                Vec::new()
            },
            executor: GameExecutor::Unity,
            hardcore_scope: scope,
            current_observation: None,
            interim_tool_speech: self.interim_tool_speech,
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

    fn is_player_reply(&self) -> bool {
        matches!(self.kind.as_str(), "answer" | "easel_drawing")
            && self.sender.eq_ignore_ascii_case("Player")
    }

    fn attach_easel_drawing(
        &self,
        api: &GameLinkServices,
        message: &mut ConversationMessage,
    ) -> Result<(), String> {
        use crate::{
            timeline::visual_assets,
            vision::{ImageInput, MAX_FILE_BYTES, Perspective, Trigger, VisualSource},
        };
        use base64::{Engine as _, engine::general_purpose::STANDARD};

        let access = VisualAccess::begin(&api.settings)?;
        if !access.capture().game_images_allowed {
            return Err("Blocked by settings".into());
        }
        if self.context.get("image_source").and_then(Value::as_str) != Some("easel")
            || self
                .context
                .get("image_manifest_path")
                .is_some_and(|path| !path.is_null())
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
        let store = api
            .timeline_assets
            .as_ref()
            .ok_or("Timeline asset owner unavailable")?;
        let prepared = visual_assets::prepare(
            store,
            VisualSource::Easel,
            Perspective::Player,
            Trigger::ExplicitSend,
            &[ImageInput {
                media_type,
                bytes: &bytes,
            }],
        )
        .map_err(|error| error.to_string())?;

        let mut text =
            "[Easel drawing] The player is showing you their drawing from the in-game easel."
                .to_owned();
        if let Some(prompt) = self.text(&["message"]) {
            text.push('\n');
            text.push_str(prompt);
        }
        let parts = std::iter::once(TimelineMessagePart::Text { text })
            .chain(
                prepared
                    .assets
                    .into_iter()
                    .map(|asset| TimelineMessagePart::Image { asset }),
            )
            .collect::<Vec<_>>();
        let content = serde_json::to_value(parts).expect("typed message parts serialize to JSON");
        if !access.current(VisualContent::Images) {
            return Err("settings changed during easel drawing import".into());
        }
        message.content = content;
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
        if self.context.get("image_source").and_then(Value::as_str) == Some("mita_camera")
            && let Some(event) = self.publish_camera_frames(api, session, CameraMode::Continuous)?
        {
            Arc::make_mut(context).current_observation = Some(event);
        }
        Ok(())
    }

    fn publish_camera_frames(
        &self,
        api: &GameLinkServices,
        session: Uuid,
        mode: CameraMode,
    ) -> Result<Option<EventId>, String> {
        use crate::{
            timeline::visual_assets,
            vision::{
                ImageInput, MAX_CAPTURE_BYTES, MAX_GAME_CAMERA_FRAMES, Perspective, Trigger,
                VisualSource,
            },
        };
        use base64::{Engine as _, engine::general_purpose::STANDARD};

        let access = VisualAccess::begin(&api.settings)?;
        let camera = access.capture().effective_game_camera();
        let enabled = camera.enabled
            && match mode {
                CameraMode::Continuous => camera.continuous,
                CameraMode::OnDemand => camera.on_demand,
            };
        if !enabled {
            return match mode {
                CameraMode::Continuous => Ok(None),
                CameraMode::OnDemand => Err("in-game camera snapshots are disabled".into()),
            };
        }
        if self.context.get("image_source").and_then(Value::as_str) != Some("mita_camera") {
            return Err("camera observation requires a Mita camera source".into());
        }
        if self
            .context
            .get("image_manifest_path")
            .is_some_and(|path| !path.is_null())
        {
            return Err("in-game camera requires socket transfer".into());
        }
        let encoded = self
            .context
            .get("image_base64_list")
            .and_then(Value::as_array)
            .ok_or("camera observation contains no frames")?;
        if encoded.is_empty()
            || encoded.len()
                > MAX_GAME_CAMERA_FRAMES.min(camera.frames_to_send.min(camera.max_frames).into())
        {
            return Err("invalid camera frame count".into());
        }
        let admission = {
            let timeline = api.timeline.lock().map_err(|_| "timeline poisoned")?;
            timeline
                .assert_sandbox_write()
                .map_err(|error| error.to_string())?;
            timeline
                .admission(self.character, timeline.selection())
                .map_err(|error| error.to_string())?
        };
        // Unity sends newest first. Timeline and providers present visual sequences chronologically.
        let bytes = encoded
            .iter()
            .rev()
            .map(|value| {
                let encoded = value.as_str().ok_or("camera frame is not base64")?;
                if encoded.len() > MAX_CAPTURE_BYTES.div_ceil(3) * 4 {
                    return Err("camera frame exceeds its size limit");
                }
                STANDARD
                    .decode(encoded)
                    .map_err(|_| "invalid camera frame base64")
            })
            .collect::<Result<Vec<_>, _>>()?;
        let assets = api
            .timeline_assets
            .as_ref()
            .ok_or("Timeline asset owner unavailable")?;
        let inputs = bytes
            .iter()
            .map(|bytes| ImageInput {
                media_type: "image/jpeg",
                bytes,
            })
            .collect::<Vec<_>>();
        let trigger = if mode == CameraMode::OnDemand {
            Trigger::OnDemand
        } else if self.kind == "answer" {
            Trigger::PlayerTurn
        } else {
            Trigger::AutomaticReaction
        };
        let prepared = visual_assets::prepare(
            assets,
            VisualSource::MitaCamera,
            Perspective::Character,
            trigger,
            &inputs,
        )
        .map_err(|error| error.to_string())?;
        let event_id = if mode == CameraMode::OnDemand {
            EventId(self.req_id)
        } else {
            let key = format!("unity:continuous-camera:{}:{}", self.req_id, self.character);
            let digest = ring::digest::digest(&ring::digest::SHA256, key.as_bytes());
            let mut id = [0; 16];
            id.copy_from_slice(&digest.as_ref()[..16]);
            EventId(Uuid::from_bytes(id))
        };
        let time = crate::timeline::domain::EventDraft::new(EventKind::CharacterObservation)
            .occurred_at_unix_ms;
        let observation = CameraObservation {
            event_id,
            character: self.character,
            occurred_at_unix_ms: time,
            game_session: (mode == CameraMode::OnDemand).then_some(session),
            mode,
            provenance: prepared.provenance,
            frames: prepared
                .assets
                .into_iter()
                .map(|asset| CameraFrame {
                    captured_at_unix_ms: None,
                    asset,
                })
                .collect(),
        };
        let mut timeline = api.timeline.lock().map_err(|_| "timeline poisoned")?;
        if !access.current(VisualContent::Images) {
            return Err("camera settings changed during capture".into());
        }
        timeline
            .publish_camera_observation(admission, observation)
            .map_err(|error| error.to_string())?;
        Ok(Some(event_id))
    }

    fn attach_tv_observation(
        &self,
        api: &GameLinkServices,
        context: &mut Arc<GameRuntimeContext>,
    ) -> Result<(), String> {
        use crate::{
            timeline::visual_assets,
            vision::{
                ImageInput, MAX_CAPTURE_BYTES, MAX_TV_FRAMES, Perspective, Trigger, VisualSource,
            },
        };
        use base64::{Engine as _, engine::general_purpose::STANDARD};

        let tv_images =
            self.context.get("image_source").and_then(Value::as_str) == Some("tv_observer");
        let Some(metadata) = self.context.get("tv_observation") else {
            return if tv_images {
                Err("TV frames require observation metadata".into())
            } else {
                Ok(())
            };
        };
        if context.hardcore_scope.is_some() {
            return Err("TV observations require the Sandbox task route".into());
        }
        let access = VisualAccess::begin(&api.settings)?;
        let automatic = self.kind == "react";
        let admission = {
            let timeline = api.timeline.lock().map_err(|_| "timeline poisoned")?;
            timeline
                .assert_sandbox_write()
                .map_err(|error| error.to_string())?;
            timeline
                .admission(self.character, timeline.selection())
                .map_err(|error| error.to_string())?
        };
        let mut frames = Vec::new();
        let observation = if tv_images && access.capture().game_images_allowed {
            if self
                .context
                .get("image_manifest_path")
                .is_some_and(|path| !path.is_null())
            {
                return Err("TV images require socket transfer".into());
            }
            let encoded = match self.context.get("image_base64_list") {
                None | Some(Value::Null) => &[][..],
                Some(value) => value.as_array().ok_or("invalid TV frame list")?.as_slice(),
            };
            if encoded.len() > MAX_TV_FRAMES
                || metadata["frame_count"].as_u64() != Some(encoded.len() as u64)
            {
                return Err("TV observation does not match the attached frames".into());
            }
            let observation = TvObservation::from_wire(metadata, encoded.len(), automatic)?;
            let bytes = encoded
                .iter()
                .map(|value| {
                    let frame = value.as_str().ok_or("TV frame is not base64")?;
                    if frame.len() > MAX_CAPTURE_BYTES.div_ceil(3) * 4 {
                        return Err("TV frame exceeds its size limit");
                    }
                    STANDARD
                        .decode(frame)
                        .map_err(|_| "invalid TV frame base64")
                })
                .collect::<Result<Vec<_>, _>>()?;
            if !bytes.is_empty() {
                let assets = api
                    .timeline_assets
                    .as_ref()
                    .ok_or("Timeline asset owner unavailable")?;
                let inputs = bytes
                    .iter()
                    .map(|bytes| ImageInput {
                        media_type: "image/jpeg",
                        bytes,
                    })
                    .collect::<Vec<_>>();
                let trigger = if automatic {
                    Trigger::AutomaticReaction
                } else {
                    Trigger::PlayerTurn
                };
                frames = visual_assets::prepare(
                    assets,
                    VisualSource::TvObserver,
                    Perspective::Character,
                    trigger,
                    &inputs,
                )
                .map_err(|error| error.to_string())?
                .assets;
            }
            observation
        } else {
            TvObservation::from_wire(metadata, 0, automatic)?
        };
        let mut timeline = api.timeline.lock().map_err(|_| "timeline poisoned")?;
        let content = if frames.is_empty() {
            VisualContent::Metadata
        } else {
            VisualContent::Images
        };
        if !access.current(content) {
            return Err("settings changed during TV observation".into());
        }
        let fact = timeline
            .publish_tv_observation(
                admission,
                self.character,
                RequestId(self.req_id),
                observation,
                frames,
            )
            .map_err(|error| error.to_string())?;
        Arc::make_mut(context).current_observation = Some(fact.draft.id);
        Ok(())
    }

    fn submit(
        &self,
        api: &GameLinkServices,
        session: Uuid,
        scope: Option<HardcoreTurnScope>,
        durable: Option<(RequestId, bool)>,
        route: &mut TaskRoute,
    ) -> Result<RequestHandle, String> {
        if self.kind == "answer"
            && self.context.contains_key("runtime_events")
            && !crate::game_context::unity_prompt::visible_to(&self.data, self.character)
        {
            return Err("invalid Unity runtime recipient".into());
        }
        let exact = scope.is_some();
        let mut context = self.game_context(scope)?;
        let personal = api.prompt_modes.current().personal_for(self.character)?;
        if context.qualitative_relationships && !personal {
            return Err("relationship mode changed, refresh the active prompt".into());
        }
        if personal {
            Arc::make_mut(&mut context).qualitative_relationships = true;
        }
        let source = RequestSource::Game(session);
        let audience = self.response_audience(Some(&self.sender));
        let runtime_turn = {
            let timeline = api.timeline.lock().map_err(|_| "timeline poisoned")?;
            timeline
                .for_game_scope(self.character, context.hardcore_scope.as_ref())
                .map_err(|error| error.to_string())?;
            timeline
                .assert_gameplay_ready()
                .map_err(|error| error.to_string())?;
            if context
                .capabilities
                .iter()
                .any(|name| name == crate::relationships::CAPABILITY)
            {
                let matches_id = |field: &str, expected: Uuid| {
                    self.context
                        .get(field)
                        .and_then(Value::as_str)
                        .and_then(|id| Uuid::parse_str(id).ok())
                        == Some(expected)
                };
                if !matches_id("relationship_session", timeline.session().0)
                    || !matches_id("relationship_branch", timeline.selection().branch_id.0)
                {
                    return Err("relationship scope is stale".into());
                }
                if let Some(scope) = &context.hardcore_scope {
                    for peer in &context.relationship_social.nearby {
                        let stamp = HardcoreTurnScope {
                            actor_instance_id: peer.actor_id.clone(),
                            character_id: peer.character,
                            epoch: peer.epoch.ok_or("missing peer epoch")?,
                            ..scope.clone()
                        };
                        timeline
                            .for_game_scope(peer.character, Some(&stamp))
                            .map_err(|error| error.to_string())?;
                    }
                }
            }
            if matches!(self.kind.as_str(), "answer" | "react")
                && context.executor == GameExecutor::Unity
                && context.hardcore_scope.is_none()
                && (self.kind == "react" || self.context.contains_key("runtime_events"))
                && !durable.is_some_and(|(_, exists)| exists)
            {
                Some(
                    timeline
                        .capture_turn(self.character, None, timeline.anchor())
                        .map_err(|error| error.to_string())?,
                )
            } else {
                None
            }
        };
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
                let fence = {
                    let mut timeline = api.timeline.lock().map_err(|_| "timeline poisoned")?;
                    match runtime_turn {
                        Some(turn) => self.record_runtime_events(&mut timeline, turn)?,
                        None => TimelineFence { at: timeline.anchor(), selection: timeline.selection() },
                    }
                };
                let mut message = ConversationMessage::new(
                    unity_id(self.req_id),
                    ConversationSpeaker::Player,
                    json!(text),
                    audience.seen_by.iter().copied(),
                );
                message.id = EventId(self.req_id);
                message.audience = self.audience();
                if drawing && !durable.is_some_and(|(_, exists)| exists) {
                    self.attach_easel_drawing(api, &mut message)?;
                }
                let reply = ReplyRequest::new(self.character, message.id, source)
                    .with_audience(audience)
                    .with_game_context(context.clone());
                if exact {
                    route.hardcore = Some(ExactCommand::Reply(reply.clone()));
                }
                if durable.is_some() && !drawing {
                    route.retry = Some((session, SandboxRetry::Reply(
                        reply.clone().with_game_context(retry_context(context)),
                    )));
                }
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
                let (audience, fence) = {
                    let mut timeline = api.timeline.lock().map_err(|_| "timeline poisoned")?;
                    let cause = timeline.reaction_cause_at(
                        self.character, crate::request::TurnIntent::Reply(EventId(origin)), timeline.anchor(),
                    ).map_err(|error| error.to_string())?;
                    let audience = self.response_audience(cause.as_ref().and_then(|fact| fact.draft.actor.as_deref()));
                    let fence = runtime_turn.map(|turn| self.record_runtime_events(&mut timeline, turn)).transpose()?;
                    (audience, fence)
                };
                let mut reply = ReplyRequest::new(self.character, EventId(origin), source)
                    .with_audience(audience)
                    .with_game_context(context);
                if let Some(fence) = fence {
                    reply = reply.with_admission_fence(fence);
                }
                if exact {
                    route.hardcore = Some(ExactCommand::Reply(reply.clone()));
                }
                api.chat.send(reply)
            }
            "react" => {
                if let Some(turn) = runtime_turn {
                    let batch = self.sandbox_reaction_batch()?;
                    if batch.has_trigger() {
                        self.attach_turn_observation(api, session, &mut context)?;
                    }
                    let mut timeline = api.timeline.lock().map_err(|_| "timeline poisoned")?;
                    self.record_reaction(&mut timeline, turn, batch)?;
                } else {
                    let events = self.reaction_events(&audience)?;
                    self.attach_turn_observation(api, session, &mut context)?;
                    let mut timeline = api.timeline.lock().map_err(|_| "timeline poisoned")?;
                    let mut instance = timeline.for_game_scope(self.character, context.hardcore_scope.as_ref())
                        .map_err(|error| error.to_string())?;
                    let timeline = instance.as_mut().map_or(&mut *timeline, |(_, scoped)| scoped);
                    let expected = timeline.selection();
                    timeline
                        .ingest_semantic_events(
                            expected,
                            SemanticBatch::new(format!("unity:react:{}", self.req_id), events),
                        )
                        .map_err(|error| error.to_string())?;
                }
                let request = self.reaction_request(source, audience, context.clone());
                if exact {
                    route.hardcore = Some(ExactCommand::React(request.clone()));
                }
                if let Some((id, _)) = durable {
                    route.retry = Some((session, SandboxRetry::PrivateReaction(
                        request.clone().with_game_context(retry_context(context)),
                    )));
                    api.chat.unity_player_reaction(request, id)
                } else {
                    api.chat.send(request)
                }
            }
            "camera_snapshot_result" => {
                Arc::make_mut(&mut context).current_observation =
                    self.publish_camera_frames(api, session, CameraMode::OnDemand)?;
                let request = InitiateRequest::new(self.character,
                    "A snapshot from your own eyes has arrived. Respond based on the received image; do not request another snapshot in this turn.", source)
                    .with_audience(audience).with_game_context(context);
                if exact { route.hardcore = Some(ExactCommand::Initiate(request.clone())); }
                api.chat.send(request)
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
                let request = InitiateRequest::new(self.character, instruction, source)
                        .with_audience(audience)
                        .with_game_context(context);
                if exact { route.hardcore = Some(ExactCommand::Initiate(request.clone())); }
                api.chat.send(request)
            }
            _ => return Err(format!("unsupported Unity task type {}", self.kind)),
        }
        .map_err(|error| match error {
            SubmitError::GameRequestsDisabled => "Blocked by settings".to_owned(),
            error => error.to_string(),
        })
    }
}

fn retry_context(mut context: Arc<GameRuntimeContext>) -> Arc<GameRuntimeContext> {
    if context.scene_directives.is_some() {
        Arc::make_mut(&mut context).scene_directives = None;
    }
    context
}

#[derive(Clone)]
enum SandboxRetry {
    Reply(ReplyRequest),
    PrivateReaction(ReactRequest),
}

impl SandboxRetry {
    fn intent(&self) -> TurnIntent {
        use crate::request::GenerationCommand;
        match self {
            Self::Reply(request) => request.intent(),
            Self::PrivateReaction(request) => request.intent(),
        }
    }
}

#[derive(Clone)]
enum ExactCommand {
    Reply(ReplyRequest),
    React(ReactRequest),
    Initiate(InitiateRequest),
}

#[derive(Clone)]
pub(super) struct TaskRoute {
    observation: Option<directives::Observation>,
    hardcore: Option<ExactCommand>,
    retry: Option<(Uuid, SandboxRetry)>,
    data: Value,
    kind: &'static str,
}

impl TaskRoute {
    pub(super) fn new(req_id: impl serde::Serialize, character: &str, event: &str) -> Self {
        Self {
            observation: None,
            retry: None,
            hardcore: None,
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

    pub(super) async fn update(&self, snapshot: &RequestSnapshot) -> (Value, Option<VoiceFile>) {
        let mut staged = None;
        let (status, mut result, mut error) = match &snapshot.state {
            RequestState::Processing(crate::request::ProcessingStage::GeneratingVoice {
                ..
            }) => ("VOICING", json!({}), None),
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
            match VoiceFile::stage(audio.clone()).await {
                Ok(file) => {
                    result["voiceover_path"] = json!(file.path());
                    staged = Some(file);
                }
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
            if matches!(
                snapshot.state,
                RequestState::Finished(RequestOutcome::TextGenerationFailed(_))
            ) {
                result["hardcore_provider_failure"] = json!(true);
            }
            error = error.map(|_| "Hardcore dialogue could not finish".into());
        }
        let mut frame = self.frame(
            snapshot.metadata.id.0,
            snapshot.revision,
            status,
            result,
            error.as_deref(),
        );
        if snapshot.metadata.character_id != CharacterId::GameMaster
            && let RequestState::Finished(
                RequestOutcome::Success(response)
                | RequestOutcome::VoiceGenerationFailed { response, .. },
            ) = &snapshot.state
        {
            let stamp = &self.data["hardcore_actor_memory"];
            if !stamp.is_object() {
                frame["body"]["data"]["character_stats"] = character_stats(&response.state_after);
            }
            if let Some(access) = &response.player_access
                && let Some(receipt) = access.unity_receipt(stamp)
            {
                frame["body"]["result"]["player_access"] = receipt;
            }
        }
        (frame, staged)
    }

    fn frame(
        &self,
        uid: Uuid,
        revision: u64,
        status: &str,
        mut result: Value,
        error: Option<&str>,
    ) -> Value {
        if status == "SUCCESS" && self.data["event_type"] == "game_master_observe" {
            directives::control_result(self.observation.as_ref(), uid, &mut result);
        }
        json!({
            "type": "task_update", "uid": uid, "status": status,
            "body": { "uid": uid, "revision": revision, "status": status, "type": self.kind,
                      "data": self.data, "result": result, "error": error, "created_at": 0, "updated_at": 0 },
        })
    }
}

fn refresh_voice_path(mut frame: Value) -> Value {
    if let Some(result) = frame["body"]["result"].as_object_mut()
        && result
            .get("voiceover_path")
            .and_then(Value::as_str)
            .is_some_and(|path| !std::path::Path::new(path).is_file())
    {
        result.remove("voiceover_path");
    }
    frame
}

fn character_stats(state: &crate::character_state::CharacterState) -> Value {
    json!(crate::character_state::CharacterBehavior {
        attitude: state.attitude,
        boredom: state.boredom,
        stress: state.stress,
    })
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

    async fn visual_settings() -> Arc<SettingsOwner> {
        use crate::settings::{
            AppSettings, MemorySettingsRepository, SettingsConfig, SettingsLifecycle,
            SettingsSource,
        };
        let mut profile = AppSettings::initial_profile();
        profile.capture.game_images_allowed = true;
        profile.capture.game_camera.enabled = true;
        profile.capture.game_camera.continuous = true;
        SettingsLifecycle::prepare(SettingsConfig {
            source: SettingsSource::initial(profile),
            repository: Arc::new(MemorySettingsRepository::new()),
        })
        .await
        .unwrap()
        .owner()
    }

    #[tokio::test]
    async fn unity_visual_access_ignores_unrelated_edits_without_publishing_settings() {
        use crate::settings::{VoiceSettings, Volume};

        let owner = visual_settings().await;
        let access = VisualAccess::begin(&owner).unwrap();
        owner
            .edit::<VoiceSettings>(|voice| voice.volume = Volume::new(31).unwrap())
            .unwrap();
        let latest = owner.snapshot_all().unwrap();
        assert_ne!(access.initial.revision, latest.revision);
        let updates = owner.subscribe();
        assert!(access.current(VisualContent::Images));
        assert!(access.current(VisualContent::Metadata));
        assert!(Arc::ptr_eq(&latest, &owner.snapshot_all().unwrap()));
        assert!(!updates.has_changed().unwrap());
    }

    #[tokio::test]
    async fn unity_visual_access_revocation_survives_restore_and_keeps_tv_metadata() {
        let owner = visual_settings().await;
        let access = VisualAccess::begin(&owner).unwrap();
        owner
            .edit::<CaptureSettings>(|capture| capture.game_images_allowed = false)
            .unwrap();
        assert!(!access.current(VisualContent::Images));
        assert!(access.current(VisualContent::Metadata));
        let denied = VisualAccess::begin(&owner).unwrap();
        assert!(!denied.current(VisualContent::Images));
        owner
            .edit::<CaptureSettings>(|capture| capture.game_images_allowed = true)
            .unwrap();
        let restored = owner.snapshot_all().unwrap();
        let updates = owner.subscribe();
        assert!(!access.current(VisualContent::Images));
        assert!(access.current(VisualContent::Metadata));
        assert!(!denied.current(VisualContent::Images));
        assert!(Arc::ptr_eq(&restored, &owner.snapshot_all().unwrap()));
        assert!(!updates.has_changed().unwrap());
        let fresh = VisualAccess::begin(&owner).unwrap();
        assert!(fresh.current(VisualContent::Images));
        owner
            .edit::<CaptureSettings>(|capture| capture.game_camera.continuous = false)
            .unwrap();
        assert!(!fresh.current(VisualContent::Images));
        assert!(fresh.current(VisualContent::Metadata));
    }

    #[tokio::test]
    async fn unity_visual_access_rejects_disabled_or_ignored_link_even_after_restore() {
        for disable in [false, true] {
            let owner = visual_settings().await;
            let access = VisualAccess::begin(&owner).unwrap();
            owner
                .edit::<GameLinkSettings>(|link| {
                    if disable {
                        link.enabled = false;
                    } else {
                        link.ignore_requests = true;
                    }
                })
                .unwrap();
            assert!(VisualAccess::begin(&owner).is_err());
            assert!(!access.current(VisualContent::Images));
            assert!(!access.current(VisualContent::Metadata));
            owner
                .edit::<GameLinkSettings>(|link| {
                    link.enabled = true;
                    link.ignore_requests = false;
                })
                .unwrap();
            assert!(!access.current(VisualContent::Images));
            assert!(!access.current(VisualContent::Metadata));
            let fresh = VisualAccess::begin(&owner).unwrap();
            assert!(fresh.current(VisualContent::Images));
            owner.close();
            assert!(!fresh.current(VisualContent::Images));
            assert!(!fresh.current(VisualContent::Metadata));
        }
    }

    fn reaction_task(data: Value) -> Task {
        serde_json::from_value(json!({
            "req_id":Uuid::new_v4(), "character":"Kind", "type":"react",
            "sender":"Player", "participants":["Kind","Crazy"], "data":data
        }))
        .unwrap()
    }

    #[test]
    fn ordinary_reactions_do_not_negotiate_player_relationships() {
        let mut task = reaction_task(json!({}));
        task.kind = "answer".into();
        assert!(task.game_context(None).unwrap().capabilities.is_empty());
        task.context.insert("relationship_version".into(), json!(1));
        assert_eq!(
            task.game_context(None).unwrap().capabilities,
            vec![crate::relationships::CAPABILITY]
        );
        task.context
            .insert("relationship_time_ms".into(), json!(1250));
        assert_eq!(
            task.game_context(None).unwrap().relationship_time_ms,
            Some(1250)
        );
        task.context
            .insert("relationship_time_ms".into(), json!(-5));
        assert!(task.game_context(None).is_err());
        task.sender = "Crazy".into();
        assert_eq!(task.game_context(None).unwrap().relationship_time_ms, None);
        assert!(task.game_context(None).unwrap().capabilities.is_empty());
        task.sender = "Player".into();
        task.kind = "react".into();
        assert!(task.game_context(None).unwrap().capabilities.is_empty());
        task.context.insert("relationship_mode".into(), json!(1));
        let reaction = task.game_context(None).unwrap();
        assert!(reaction.qualitative_relationships);
        assert!(reaction.capabilities.is_empty());
        assert_eq!(reaction.relationship_time_ms, None);
    }

    #[test]
    fn response_targets_the_source_without_granting_any_witness_access() {
        let task = reaction_task(json!({}));
        let incoming = task.audience();
        assert_eq!(
            incoming.targets,
            [ConversationSpeaker::Character(CharacterId::Kind)].into()
        );
        for (actor, target) in [
            ("player", ConversationSpeaker::Player),
            ("Crazy", ConversationSpeaker::Character(CharacterId::Crazy)),
            (
                "Cappie",
                ConversationSpeaker::Character(CharacterId::Cappie),
            ),
        ] {
            let response = task.response_audience(Some(actor));
            assert_eq!(response.targets, [target].into());
            assert_eq!(response.seen_by, incoming.seen_by);
        }
        assert!(task.response_audience(Some("Kind")).targets.is_empty());
        assert!(task.response_audience(None).targets.is_empty());
    }

    fn interaction_request() -> Task {
        let mut task = reaction_task(json!({
            "reason_type":"PlayerInteractionRequest",
            "reason_content":"The player requests permission for hug.",
            "relationship_ask":"hug", "observer_character_id":"Kind", "react_level":"Answer"
        }));
        task.participants = vec!["Kind".into()];
        task.context = serde_json::from_value(json!({
            "relationship_version":1, "relationship_social":{"ask":"hug"},
            "relationship_time_ms":1250, "worldMita":"House",
            "dialogue":{"participants":[{"character_id":"Kind"},{"character_id":"Crazy"}]}
        }))
        .unwrap();
        task
    }

    fn lap_request() -> Task {
        let mut task = interaction_request();
        task.data
            .insert("relationship_ask".into(), json!("lap_rest"));
        task.data.insert(
            "reason_content".into(),
            json!("The player requests permission for lap_rest."),
        );
        task.context.get_mut("relationship_social").unwrap()["ask"] = json!("lap_rest");
        task
    }

    #[test]
    fn directional_lap_requests_require_matching_roles() {
        for (role, other) in [
            ("player_rests", "mita_rests"),
            ("mita_rests", "player_rests"),
        ] {
            let mut task = lap_request();
            let action = format!("lap_{role}");
            task.data.insert("relationship_ask".into(), json!(action));
            task.data.insert(
                "reason_content".into(),
                json!(format!("The player requests permission for {action}.")),
            );
            task.context.get_mut("relationship_social").unwrap()["ask"] = json!(action);
            assert!(task.sandbox_input().is_err());
            task.data.insert("lap_rest_role".into(), json!(other));
            assert!(task.sandbox_input().is_err());
            task.data.insert("lap_rest_role".into(), json!(role));
            let context = task.game_context(None).unwrap();
            assert_eq!(
                context.relationship_social.ask.as_deref(),
                Some(action.as_str())
            );
            let events = task.reaction_events(&task.audience()).unwrap();
            assert_eq!(events[0].payload["relationship_ask"], action);
            assert_eq!(events[0].payload["lap_rest_role"], role);
        }
    }

    #[test]
    fn legacy_lap_direction_is_private_context() {
        for (role, description) in [
            (
                "player_rests",
                "The player wants to rest their head on your lap.",
            ),
            (
                "mita_rests",
                "The player offers you their lap to rest your head on.",
            ),
        ] {
            let mut task = lap_request();
            task.data.insert("lap_rest_role".into(), json!(role));
            let context = task.game_context(None).unwrap();
            assert_eq!(context.relationship_social.ask.as_deref(), Some("lap_rest"));
            assert_eq!(
                context.relationship_social.lap_role.unwrap().description(),
                description
            );
            let mut timeline = crate::timeline::SessionTimeline::new();
            for _ in 0..2 {
                let turn = timeline
                    .capture_turn(task.character, None, timeline.anchor())
                    .unwrap();
                task.record_reaction(&mut timeline, turn, task.sandbox_reaction_batch().unwrap())
                    .unwrap();
            }
            let facts = timeline.read_prefix(timeline.anchor()).unwrap();
            assert_eq!(facts.len(), 1);
            let event = &facts[0].draft;
            assert_eq!(event.observers, [CharacterId::Kind].into());
            assert_eq!(event.payload["relationship_ask"], "lap_rest");
            assert_eq!(event.payload["lap_rest_role"], role);
            assert!(
                event.payload["text"]
                    .as_str()
                    .unwrap()
                    .ends_with(description)
            );
        }
        let task = lap_request();
        assert!(
            task.game_context(None)
                .unwrap()
                .relationship_social
                .lap_role
                .is_none()
        );
        let events = task.reaction_events(&task.audience()).unwrap();
        assert!(!events[0].payload.contains_key("lap_rest_role"));
        assert_eq!(
            events[0].payload["text"],
            "[PlayerInteractionRequest] The player requests permission for lap_rest."
        );
    }

    #[test]
    fn lap_direction_requires_a_matching_private_request() {
        for value in [Value::Null, json!(1), json!("player"), json!("mita_rests ")] {
            let mut task = lap_request();
            task.data.insert("lap_rest_role".into(), value);
            assert!(task.sandbox_input().is_err());
        }
        for mut task in [
            interaction_request(),
            reaction_task(json!({"reason":"Hello"})),
        ] {
            task.data
                .insert("lap_rest_role".into(), json!("mita_rests"));
            assert!(task.sandbox_input().is_err());
        }
    }

    #[test]
    fn permission_replay_keeps_one_private_reaction_and_retry_cause() {
        use crate::timeline::{ContextPosition, SessionTimeline};

        let task = interaction_request();
        let intent = task.sandbox_input().unwrap().unwrap();
        assert_eq!(intent, TurnIntent::React(EventId(task.req_id)));
        let context = task.game_context(None).unwrap();
        assert_eq!(context.capabilities, vec![crate::relationships::CAPABILITY]);
        assert_eq!(context.relationship_time_ms, Some(1250));
        let audience = task.response_audience(Some(&task.sender));
        assert_eq!(audience.seen_by, [CharacterId::Kind].into());
        assert_eq!(audience.targets, [ConversationSpeaker::Player].into());
        let request = task.reaction_request(RequestSource::Game(Uuid::new_v4()), audience, context);
        assert_eq!(SandboxRetry::PrivateReaction(request).intent(), intent);

        let mut timeline = SessionTimeline::new();
        for _ in 0..2 {
            let turn = timeline
                .capture_turn(task.character, None, timeline.anchor())
                .unwrap();
            task.record_reaction(&mut timeline, turn, task.sandbox_reaction_batch().unwrap())
                .unwrap();
        }
        let facts = timeline.read_prefix(timeline.anchor()).unwrap();
        assert_eq!(facts.len(), 1);
        let event = &facts[0].draft;
        assert_eq!(event.kind, EventKind::UnityEvent);
        assert_eq!(event.id, EventId(task.req_id));
        assert!(event.actor.is_none());
        assert_eq!(event.observers, [CharacterId::Kind].into());
        assert_eq!(event.payload["relationship_ask"], "hug");
        assert_eq!(
            event.payload["text"],
            "[PlayerInteractionRequest] The player requests permission for hug."
        );
        assert!(
            timeline
                .unity_retry_anchor(task.character, RequestId(task.req_id), intent)
                .is_ok()
        );
        for (actor, count) in [(CharacterId::Kind, 1), (CharacterId::Crazy, 0)] {
            let prompt = timeline
                .capture_context(actor, ContextPosition::Latest)
                .ok()
                .unwrap();
            assert_eq!(prompt.view.world_events().len(), count);
        }
    }

    #[test]
    fn permission_requires_exact_private_data_and_matching_canonical_action() {
        for (key, value) in [
            ("message", json!("May I?")),
            ("speech", json!("May I?")),
            ("observer_character_id", json!("Crazy")),
            ("observers", json!(["Kind", "Crazy"])),
            ("reaction_events", json!([])),
            (
                "player_gift_offer_id",
                json!("6da895d43d0846fcb2b0f6ea3c754681"),
            ),
            ("reason_type", json!("PlayerItemOffer")),
            (
                "reason_content",
                json!("The player requests permission for kiss."),
            ),
            ("react_level", json!("Observe")),
            ("relationship_ask", Value::Null),
        ] {
            let mut task = interaction_request();
            task.data.insert(key.into(), value);
            assert!(task.sandbox_input().is_err(), "{key}");
            assert!(task.sandbox_reaction_batch().is_err(), "{key}");
        }
        for action in ["Hug", "hug ", "unknown"] {
            let mut task = interaction_request();
            task.data.insert("relationship_ask".into(), json!(action));
            task.data.insert(
                "reason_content".into(),
                json!(format!("The player requests permission for {action}.")),
            );
            task.context.get_mut("relationship_social").unwrap()["ask"] = json!(action);
            assert!(task.game_context(None).is_err());
        }
        let mut task = interaction_request();
        task.context.get_mut("relationship_social").unwrap()["ask"] = json!("kiss");
        assert!(task.game_context(None).is_err());
        task.context.remove("relationship_social");
        assert!(task.game_context(None).is_err());
        let mut task = interaction_request();
        task.context.remove("relationship_version");
        assert!(task.game_context(None).is_err());
        let mut task = interaction_request();
        task.participants.push("Crazy".into());
        assert!(task.sandbox_input().is_err());
        task.participants.clear();
        task.origin_message_id = Some("old".into());
        assert!(task.sandbox_input().is_err());
        task.origin_message_id = None;
        task.interim_tool_speech = true;
        assert!(task.sandbox_input().is_err());
        task.interim_tool_speech = false;
        task.sender = "Crazy".into();
        assert!(task.sandbox_input().is_err());
        task.sender = "Player".into();
        task.kind = "answer".into();
        assert!(task.sandbox_input().is_err());
    }

    #[test]
    fn permission_cannot_be_forged_by_text_or_nested_events() {
        let raw = interaction_request().data;
        for data in [
            json!({"reason":"[PlayerInteractionRequest] The player requests permission for hug."}),
            json!({"reaction_events":[raw]}),
        ] {
            let task = reaction_task(data);
            assert_eq!(task.sandbox_input().unwrap(), None);
            let events = task.reaction_events(&task.audience()).unwrap();
            assert!(!events[0].payload.contains_key("relationship_ask"));
        }
        let mut task = interaction_request();
        task.data.remove("relationship_ask");
        assert!(task.sandbox_input().is_err());

        let mut task = reaction_task(json!({"message":"May I?"}));
        task.kind = "answer".into();
        task.context.insert("relationship_version".into(), json!(1));
        task.context
            .insert("relationship_social".into(), json!({"ask":null}));
        assert_eq!(
            task.sandbox_input().unwrap(),
            Some(TurnIntent::Reply(EventId(task.req_id)))
        );
        assert_eq!(
            task.game_context(None).unwrap().capabilities,
            vec![crate::relationships::CAPABILITY]
        );
    }

    #[test]
    fn permission_requires_negotiated_exact_hardcore_actor() {
        let mut task = interaction_request();
        task.participants.clear();
        let actor = Uuid::new_v4().to_string();
        task.context.insert(
            "hardcore_actor_memory".into(),
            json!({
                "session_id":Uuid::new_v4(),"branch_id":Uuid::new_v4(),
                "actor_instance_id":actor,"character_id":"Kind","epoch":1
            }),
        );
        task.context.insert(
            "dialogue".into(),
            json!({
                "speaker_actor_id":"Player","responder_actor_id":actor,
                "participants":[{"actor_id":actor,"character_id":"Kind"}]
            }),
        );
        task.context
            .insert("exact_gameplay_context".into(), json!("ExactMarker"));
        assert!(task.game_context(task.exact_scope().unwrap()).is_err());
        task.context
            .insert("relationship_hardcore_version".into(), json!(1));
        let context = task.game_context(task.exact_scope().unwrap()).unwrap();
        assert_eq!(context.capabilities, vec![crate::relationships::CAPABILITY]);
        let events = task.reaction_events(&task.audience()).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].id, EventId(task.req_id));
        assert_eq!(events[0].observers, [CharacterId::Kind].into());
        assert_eq!(events[0].payload["relationship_ask"], "hug");
        task.context.get_mut("dialogue").unwrap()["responder_actor_id"] = json!(Uuid::new_v4());
        assert!(task.reaction_events(&task.audience()).is_err());
    }

    fn player_gift() -> Task {
        let token = "6da895d43d0846fcb2b0f6ea3c754681";
        let mut task = reaction_task(json!({
            "player_gift_offer_id":token,
            "observer_character_id":"Kind",
            "reason_type":"PlayerItemOffer",
            "reason_content":format!("The player offers you an Arcade blaster. offer_id={token}"),
            "react_level":"Answer"
        }));
        task.participants = vec!["Kind".into()];
        task
    }

    #[test]
    fn player_gift_is_one_private_world_event_even_on_replay() {
        use crate::timeline::{ContextPosition, SessionTimeline};

        let task = player_gift();
        assert!(!task.is_player_reply());
        let context = task.game_context(None).unwrap();
        assert_eq!(
            context.world["player_gift_offer_id"],
            task.data["player_gift_offer_id"]
        );

        let mut timeline = SessionTimeline::new();
        for _ in 0..2 {
            let turn = timeline
                .capture_turn(task.character, None, timeline.anchor())
                .unwrap();
            let batch = task.sandbox_reaction_batch().unwrap();
            task.record_reaction(&mut timeline, turn, batch).unwrap();
        }
        let facts = timeline.read_prefix(timeline.anchor()).unwrap();
        assert_eq!(facts.len(), 1);
        let offer = &facts[0].draft;
        assert_eq!(offer.id, EventId(task.req_id));
        assert_eq!(offer.observers, [CharacterId::Kind].into());
        assert_eq!(
            offer.payload["text"],
            "[PlayerItemOffer] The player offers you an Arcade blaster. offer_id=6da895d43d0846fcb2b0f6ea3c754681"
        );
        for (actor, count) in [(CharacterId::Kind, 1), (CharacterId::Crazy, 0)] {
            let prompt = timeline
                .capture_context(actor, ContextPosition::Latest)
                .ok()
                .unwrap();
            assert_eq!(prompt.view.world_events().len(), count);
        }
    }

    #[test]
    fn player_gift_rejects_speech_wrong_recipient_batches_and_invalid_tokens() {
        let mut speech = player_gift();
        speech.kind = "answer".into();
        assert!(speech.game_context(None).is_err());
        let mut shared = player_gift();
        shared.participants.push("Crazy".into());
        assert!(shared.game_context(None).is_err());
        for (key, value) in [
            ("message", json!("player speech")),
            ("observer_character_id", json!("Crazy")),
            ("reaction_events", json!([])),
            ("player_gift_offer_id", json!("invalid")),
        ] {
            let mut task = player_gift();
            task.data.insert(key.into(), value);
            assert!(task.game_context(None).is_err());
        }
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
        task.kind = "answer".into();
        task.context.insert("relationship_version".into(), json!(1));
        assert!(
            task.game_context(task.exact_scope().unwrap())
                .unwrap()
                .capabilities
                .is_empty()
        );
        task.context
            .insert("relationship_hardcore_version".into(), json!(1));
        let enabled = task.game_context(task.exact_scope().unwrap()).unwrap();
        assert_eq!(enabled.capabilities, vec![crate::relationships::CAPABILITY]);
        assert!(enabled.hardcore_scope.is_some());
        task.context.get_mut("dialogue").unwrap()["responder_actor_id"] = json!(Uuid::new_v4());
        assert!(task.exact_scope().is_err());
    }

    #[test]
    fn scene_skills_recheck_each_turn_and_keep_unrelated_and_shared_instructions() {
        let mut task = reaction_task(json!({"reason":"door"}));
        task.context = serde_json::from_value(json!({
            "prompt_contract_version": 2,
            "scene_mechanics": [
                {"mechanic":"radio", "skill":"audio", "state":"available"},
                {"id":"piano", "skill_id":"audio", "state":"unavailable"},
                {"mechanic":"display", "skill":"tv", "state":"missing"},
                {"mechanic":"drawing", "skill":"easel", "state":"paused"},
                "travel", {"mechanic":"TRAVEL", "skill":"travel", "state":"unavailable"}
            ],
            "skills_catalog": (["audio", "tv", "easel", "travel", "general"].map(|id|
                json!({"id":id, "title":id, "description":"", "body":format!("body-{id}")})))
        }))
        .unwrap();
        let first = task.game_context(None).unwrap();
        let initial = first.scene_skills();
        assert!(
            initial
                .load(&["audio", "general"])
                .unwrap()
                .contains("body-audio")
        );
        assert!(initial.eager().contains("body-general"));
        let prompt = |runtime: &GameRuntimeContext| {
            crate::game_context::unity_prompt::dynamic_sections(runtime, CharacterId::Kind)
                .join("\n")
        };
        assert!(first.world.contains_key("scene_mechanics"));
        assert!(!prompt(&first).contains("scene_mechanics"));
        for id in ["tv", "easel", "travel"] {
            assert!(!initial.eager().contains(&format!("body-{id}")));
            assert!(initial.load(&[id]).unwrap().contains("Unknown skill"));
        }
        let entries = task.context.get_mut("scene_mechanics").unwrap();
        entries[0]["state"] = json!("unavailable");
        entries[2]["state"] = json!("available");
        let next = task.game_context(None).unwrap();
        let updated = next.scene_skills().load(&["audio", "tv"]).unwrap();
        assert!(!updated.contains("body-audio"));
        assert!(updated.contains("body-tv"));
        task.context.remove("prompt_contract_version");
        let legacy = task.game_context(None).unwrap();
        assert!(legacy.scene_skills().eager().contains("body-audio"));
        assert!(prompt(&legacy).contains("scene_mechanics"));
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

    fn relationship_snapshot() -> (RequestSnapshot, crate::timeline::selection::TimelineTurn) {
        use crate::relationships::{Permission, PlayerAccess, PlayerPatch};
        use crate::timeline::{
            domain::BranchId,
            selection::{TimelineSelection, TimelineTurn},
        };
        let request = RequestId::new();
        let event = EventId::new();
        let branch = Uuid::new_v4();
        let turn = TimelineTurn::fixture(
            TimelineSelection {
                branch_id: BranchId(branch),
                generation: 3,
            },
            CharacterId::Kind,
            1,
            0,
            Some(event),
        );
        let session = turn.owner.session.0;
        let segment: crate::turn::ResponseSegment = serde_json::from_value(json!({
            "text": "Of course.",
            "target": "Cappie",
            "intents": [{"type": "actor.set_scale", "payload": {"scale": 1.15}}],
            "animations": ["wave"],
            "allow_sleep": true
        }))
        .unwrap();
        let reply = AcceptedResponse {
            text: Arc::from("Of course."),
            segments: vec![segment].into(),
            effects: Vec::new().into(),
            state_after: CharacterState::default(),
            event_id: event,
            context: ContextAnchor {
                branch_id: branch,
                through: 1,
            },
            audio: None,
            game_invite: None,
            player_access: Some(PlayerAccess::accepted(
                turn.owner,
                turn.selection.branch_id,
                turn.selection.generation,
                42,
                {
                    let mut projection = crate::relationships::PlayerProjection::default();
                    projection.state = PlayerPatch {
                        label: Some("Friend".into()),
                        summary: Some("private".into()),
                        carry: Some(Permission::Deny),
                        permissions: [("hug".to_owned(), Permission::Allow)].into(),
                        ..Default::default()
                    };
                    projection
                },
                None,
            )),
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
            retrieval_stage: None,
            revision: 1,
            state: RequestState::Finished(RequestOutcome::Success(reply)),
            dataset: Default::default(),
            cancel_reason: None,
            durable_resolution: None,
        };
        (snapshot, turn)
    }

    #[tokio::test]
    async fn relationships_and_validated_actions_respect_exact_gameplay_scope() {
        let (snapshot, turn) = relationship_snapshot();
        let request = snapshot.metadata.id;
        let session = turn.owner.session.0;
        let branch = turn.selection.branch_id.0;
        let mut route = TaskRoute::new(unity_id(request.0), "Kind", "answer");
        let sandbox = route.update(&snapshot).await.0;
        route.data["hardcore_actor_memory"] = json!({
            "session_id": unity_id(session),
            "branch_id": unity_id(branch),
            "actor_instance_id": "kind_actor",
            "character_id": "Kind",
            "epoch": 2
        });
        let hardcore = route.update(&snapshot).await.0;
        assert_eq!(
            sandbox["body"]["result"]["player_access"],
            json!({
                "version": 1, "session": session, "branch": branch, "owner": turn.owner.actor.0,
                "generation": 3, "revision": 42, "label": "Friend", "carry": "deny", "permissions":{"hug":"allow"}
            })
        );
        assert!(hardcore["body"]["result"].get("player_access").is_none());
        assert!(hardcore["body"]["data"].get("character_stats").is_none());
        assert!(hardcore["body"]["result"].get("character_stats").is_none());
        assert_eq!(
            sandbox["body"]["data"]["character_stats"],
            character_stats(&CharacterState::default())
        );
        let before = &sandbox["body"]["result"]["segments"][0];
        let after = &hardcore["body"]["result"]["segments"][0];
        assert_eq!(before["target"], "Cappie");
        let mut expected = before.as_object().unwrap().clone();
        expected.remove("target");
        assert_eq!(after, &Value::Object(expected));
        assert_eq!(
            hardcore["body"]["data"]["hardcore_actor_memory"],
            route.data["hardcore_actor_memory"]
        );
        assert_eq!(hardcore["status"], "SUCCESS");
    }

    #[tokio::test]
    async fn react_receipt_requires_the_exact_life_and_preserves_uuid_spelling() {
        use crate::relationships::{Permission, PlayerAccess, PlayerProjection};

        let (mut snapshot, turn) = relationship_snapshot();
        let scope = HardcoreTurnScope {
            session_id: turn.owner.session,
            branch_id: turn.selection.branch_id,
            actor_instance_id: "kind-1".into(),
            character_id: turn.character,
            epoch: 2,
        };
        snapshot.metadata.intent = TurnIntent::React(turn.trigger.unwrap());
        let RequestState::Finished(RequestOutcome::Success(reply)) = &mut snapshot.state else {
            unreachable!()
        };
        let mut projection = PlayerProjection::default();
        projection
            .state
            .permissions
            .insert("patting".into(), Permission::Once);
        projection.life = Some(scope.clone());
        reply.player_access = Some(PlayerAccess::accepted(
            turn.owner,
            turn.selection.branch_id,
            turn.selection.generation,
            42,
            projection,
            None,
        ));
        let mut route = TaskRoute::new(unity_id(snapshot.metadata.id.0), "Kind", "react");
        let legacy = json!(scope);
        let mut compact = legacy.clone();
        compact["session_id"] = json!(unity_id(scope.session_id.0));
        compact["branch_id"] = json!(unity_id(scope.branch_id.0));
        let mut mixed = compact.clone();
        mixed["branch_id"] = legacy["branch_id"].clone();
        for stamp in [&compact, &legacy, &mixed] {
            route.data["hardcore_actor_memory"] = stamp.clone();
            let frame = route.update(&snapshot).await.0;
            let access = &frame["body"]["result"]["player_access"];
            assert_eq!(access["hardcore_actor_memory"], *stamp);
            assert_eq!(access["permissions"]["patting"], "once");
            assert_eq!(access["session"], json!(scope.session_id));
            assert_eq!(access["branch"], json!(scope.branch_id));
        }

        for (key, value) in [
            ("session_id", json!(Uuid::new_v4())),
            ("branch_id", json!(Uuid::new_v4())),
            ("actor_instance_id", json!("kind-2")),
            ("character_id", json!("Crazy")),
            ("epoch", json!(3)),
            ("epoch", json!("2")),
            ("session_id", json!("bad")),
            ("branch_id", json!(scope.branch_id.0.urn().to_string())),
            ("extra", json!(true)),
        ] {
            let mut stamp = compact.clone();
            stamp[key] = value;
            route.data["hardcore_actor_memory"] = stamp;
            let frame = route.update(&snapshot).await.0;
            assert!(
                frame["body"]["result"].get("player_access").is_none(),
                "{key}"
            );
        }
        route
            .data
            .as_object_mut()
            .unwrap()
            .remove("hardcore_actor_memory");
        let frame = route.update(&snapshot).await.0;
        assert!(frame["body"]["result"].get("player_access").is_none());
    }
}
