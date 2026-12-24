//! Game-origin command and result channel. A session survives TCP reconnects for
//! the lifetime of the application; request state is owned by RequestHandle.
mod camera;
pub(crate) mod desktop;
mod unity;
mod unity_music;
mod unity_speech;
pub(crate) use unity::recover_committed_deliveries;

use crate::{
    character::CharacterId,
    game_context::GameRuntimeContext,
    identity::EventId,
    music::{
        BeatBackend, BeatCache,
        runtime::{BeatRuntime, MusicJob},
    },
    request::{
        InitiateRequest, ReactRequest, ReplyRequest, RequestHandle, RequestOutcome, RequestSource,
        RequestState,
    },
    timeline::{
        conversation::{ConversationAudience, ConversationMessage, ConversationSpeaker},
        domain::EventKind,
        ingress::{SemanticBatch, SemanticEvent},
    },
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use ring::digest::{Context, SHA256, digest};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    io,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    sync::{Mutex as AsyncMutex, Semaphore, mpsc, watch},
    task::JoinSet,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Debug, Clone, Copy)]
pub struct GameLinkConfig {
    pub bind: SocketAddr,
    pub max_command_bytes: usize,
    pub outbound_capacity: usize,
    pub max_sessions: usize,
    pub max_requests_per_session: usize,
    pub disconnected_session_ttl: Duration,
    pub max_events_per_batch: usize,
    pub max_connections: usize,
    pub handshake_timeout: Duration,
}
impl GameLinkConfig {
    pub fn new(bind: SocketAddr) -> Self {
        Self {
            bind,
            max_command_bytes: 65536,
            outbound_capacity: 64,
            max_sessions: 16,
            max_requests_per_session: 4096,
            disconnected_session_ttl: Duration::from_secs(1800),
            max_events_per_batch: 64,
            max_connections: 32,
            handshake_timeout: Duration::from_secs(10),
        }
    }
}

/// The original failure and the current game client that confirmed its exact request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnityRetry {
    pub origin: Uuid,
    pub recipient: Uuid,
    pub failed: Uuid,
    /// Only a recovered failure needs a new notice in a freshly started Rune.
    pub restored_character: Option<crate::character::CharacterId>,
}

#[derive(Clone)]
pub struct GameLinkHandle {
    address: SocketAddr,
    sessions: Arc<Sessions>,
    beats: Option<Arc<GameBeatService>>,
    lifetime: CancellationToken,
}
impl GameLinkHandle {
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// Invalidation only; the session map remains the connection authority.
    pub fn observe_connections(&self) -> watch::Receiver<()> {
        self.sessions.1.subscribe()
    }

    pub fn connected_sessions(&self) -> usize {
        self.sessions
            .0
            .lock()
            .expect("game sessions poisoned")
            .values()
            .filter(|session| session.connection.is_some())
            .count()
    }

    /// Local session and attempt eligible for a manual retry, if any.
    pub fn observe_unity_retry(&self) -> watch::Receiver<Option<UnityRetry>> {
        self.sessions.2.observe_retry()
    }

    /// Retry a failed Sandbox turn from the local UI. Requires the application's Tokio runtime.
    pub fn retry_unity_reply(&self, session: Uuid, failed: Uuid) -> Result<Uuid, String> {
        if self.lifetime.is_cancelled() {
            return Err("GameLink stopped".into());
        }
        self.sessions.2.retry_reply(session, failed)
    }

    pub fn beat_cache_view(&self) -> Result<BeatCacheView, String> {
        if self.lifetime.is_cancelled() {
            return Err("GameLink stopped".into());
        }
        self.beats
            .as_ref()
            .ok_or("Beat Sync is not configured")?
            .view()
            .map_err(|e| e.to_string())
    }

    /// Blocking indexing operation. Desktop callers run it on a blocking worker.
    pub fn index_beats(
        &self,
        cancel: &CancellationToken,
        progress: impl FnMut(crate::music::batch::BatchSummary),
    ) -> Result<crate::music::batch::BatchSummary, String> {
        if self.lifetime.is_cancelled() {
            return Err("GameLink stopped".into());
        }
        self.beats
            .as_ref()
            .ok_or("Beat Sync is not configured")?
            .index(cancel, &self.lifetime, progress)
    }

    /// Inspect request and playback state owned by the GameLink session.
    pub fn inspection(&self, session_id: Option<Uuid>, request_id: Option<Uuid>) -> Value {
        let sessions = self.sessions.0.lock().expect("game sessions poisoned");
        let connected = sessions.values().filter(|s| s.connection.is_some()).count();
        let selected = session_id.and_then(|id| sessions.get(&id));
        let session = session_id.map(|id| match selected {
            Some(session) => json!({
                "session_id": id,
                "observed": true,
                "connected": session.connection.is_some(),
                "context_revision": session.context.revision,
                "resume_count": session.resume_count,
                "receipts": session.receipts.len(),
                "playback_reports": session.playback.len(),
                "ptt_active": session.ptt.is_some_and(|ptt| ptt.active),
            }),
            None => json!({"session_id": id, "observed": false}),
        });
        let request = request_id.map(|id| {
            let receipt = selected.and_then(|session| {
                session
                    .receipts
                    .values()
                    .find_map(|(_, receipt)| match receipt {
                        Receipt::Request(handle) if handle.id().0 == id => Some(handle),
                        _ => None,
                    })
            });
            match (selected, receipt) {
                (Some(session), Some(handle)) => {
                    let snapshot = handle.snapshot();
                    let (phase, event_id) = match &snapshot.state {
                        RequestState::Pending => ("pending", None),
                        RequestState::Processing(_) => ("processing", None),
                        RequestState::Cancelled => ("cancelled", None),
                        RequestState::Finished(
                            RequestOutcome::Success(response)
                            | RequestOutcome::VoiceGenerationFailed { response, .. },
                        ) => ("finished", Some(response.event_id.0)),
                        RequestState::Finished(_) => ("finished", None),
                    };
                    json!({
                        "request_id": id,
                        "observed": true,
                        "phase": phase,
                        "terminal": snapshot.state.is_terminal(),
                        "revision": snapshot.revision,
                        "event_id": event_id,
                        "playback_phase": session.playback.get(&id).map(|p| p.phase),
                    })
                }
                _ => json!({"request_id": id, "observed": false}),
            }
        });
        json!({
            "schema_version": 1,
            "source": "game_link_protocol_session_owner",
            "enabled": true,
            "session_count": sessions.len(),
            "connected_sessions": connected,
            "session": session,
            "request": request,
            "privacy": "no session tokens, request text, or audio",
            "evidence_level": "core_gamelink_tcp_only",
            "full_stack_e2e_verified": false,
        })
    }
}

impl crate::character::UnityConnectionPresence for GameLinkHandle {
    fn is_connected(&self) -> bool {
        self.sessions
            .0
            .lock()
            .expect("game sessions poisoned")
            .values()
            .any(|s| s.protocol != SessionProtocol::Observer && s.connection.is_some())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SessionProtocol {
    GameLink,
    Unity,
    Observer,
}

struct Session {
    protocol: SessionProtocol,
    token: Uuid,
    command_gate: Arc<AsyncMutex<()>>,
    connection: Option<(Uuid, mpsc::Sender<Value>, CancellationToken)>,
    disconnected_at: Option<Instant>,
    resume_count: u64,
    receipts: HashMap<Uuid, (Value, Receipt)>,
    context: Arc<GameRuntimeContext>,
    playback: HashMap<Uuid, PlaybackReport>,
    ptt: Option<PttReport>,
}
#[derive(Clone)]
enum Receipt {
    Request(RequestHandle),
    Published(EventId),
    CameraObservation(EventId),
    Events(Vec<EventId>),
    Ack(Value),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PlaybackPhase {
    Started,
    Completed,
    Failed,
}

#[derive(Debug, Clone, Copy, Serialize)]
struct PlaybackReport {
    playback_id: Uuid,
    phase: PlaybackPhase,
}

#[derive(Debug, Clone, Copy, Serialize)]
struct PttReport {
    capture_id: Uuid,
    generation: u64,
    active: bool,
    cancelled: bool,
}

struct Sessions(
    Mutex<HashMap<Uuid, Session>>,
    watch::Sender<()>,
    Arc<unity::Hub>,
);
impl Default for Sessions {
    fn default() -> Self {
        Self(
            Mutex::new(HashMap::new()),
            watch::channel(()).0,
            Arc::default(),
        )
    }
}
impl Sessions {
    fn create(
        &self,
        connection: Uuid,
        outbound: mpsc::Sender<Value>,
        disconnect: CancellationToken,
        max: usize,
        ttl: Duration,
        protocol: SessionProtocol,
    ) -> Result<(Uuid, Uuid), &'static str> {
        let mut sessions = self.0.lock().expect("game sessions poisoned");
        sessions.retain(|_, session| {
            let expired = session
                .disconnected_at
                .is_some_and(|at| at.elapsed() >= ttl);
            if expired {
                for (_, receipt) in session.receipts.values() {
                    if let Receipt::Request(handle) = receipt {
                        handle.cancel();
                    }
                }
            }
            !expired
        });
        if sessions.len() >= max {
            return Err("game session capacity reached");
        }
        let id = Uuid::new_v4();
        let token = Uuid::new_v4();
        sessions.insert(
            id,
            Session {
                protocol,
                token,
                command_gate: Arc::new(AsyncMutex::new(())),
                connection: Some((connection, outbound, disconnect)),
                disconnected_at: None,
                resume_count: 0,
                receipts: HashMap::new(),
                context: Arc::new(GameRuntimeContext::default()),
                playback: HashMap::new(),
                ptt: None,
            },
        );
        self.1.send_replace(());
        Ok((id, token))
    }
    async fn resume(
        &self,
        id: Uuid,
        token: Uuid,
        connection: Uuid,
        outbound: mpsc::Sender<Value>,
        disconnect: CancellationToken,
        ttl: Duration,
    ) -> Result<Vec<RequestHandle>, &'static str> {
        let gate = self.command_gate(id).ok_or("unknown session")?;
        let _admission = gate.lock().await;
        let mut sessions = self.0.lock().expect("game sessions poisoned");
        let session = sessions.get_mut(&id).ok_or("unknown session")?;
        if session.protocol != SessionProtocol::GameLink || session.token != token {
            return Err("invalid session credential");
        }
        if session
            .disconnected_at
            .is_some_and(|at| at.elapsed() >= ttl)
        {
            return Err("session expired");
        }
        let reconnecting = session.connection.is_none();
        if let Some((_, _, old_disconnect)) = session.connection.take() {
            old_disconnect.cancel();
        }
        session.connection = Some((connection, outbound, disconnect));
        session.disconnected_at = None;
        session.resume_count = session.resume_count.saturating_add(1);
        if reconnecting {
            self.1.send_replace(());
        }
        Ok(session
            .receipts
            .values()
            .filter_map(|(_, receipt)| match receipt {
                Receipt::Request(handle) => Some(handle.clone()),
                _ => None,
            })
            .collect())
    }
    fn command_gate(&self, id: Uuid) -> Option<Arc<AsyncMutex<()>>> {
        self.0
            .lock()
            .expect("game sessions poisoned")
            .get(&id)
            .map(|session| Arc::clone(&session.command_gate))
    }
    fn is_active(&self, id: Uuid, connection: Uuid) -> bool {
        self.0
            .lock()
            .expect("game sessions poisoned")
            .get(&id)
            .and_then(|s| s.connection.as_ref())
            .is_some_and(|(active, _, _)| *active == connection)
    }
    fn can_record(&self, id: Uuid, max: usize) -> Result<(), &'static str> {
        let sessions = self.0.lock().expect("game sessions poisoned");
        let session = sessions.get(&id).ok_or("session not found")?;
        if session.receipts.len() >= max {
            return Err("session receipt capacity reached");
        }
        Ok(())
    }
    fn clear(&self, id: Uuid, connection: Uuid) {
        self.2.disconnect(connection);
        let mut sessions = self.0.lock().expect("game sessions poisoned");
        let Some(session) = sessions.get_mut(&id) else {
            return;
        };
        if session
            .connection
            .as_ref()
            .is_none_or(|(active, _, _)| *active != connection)
        {
            return;
        }
        match session.protocol {
            SessionProtocol::Unity | SessionProtocol::Observer => {
                sessions.remove(&id);
            }
            SessionProtocol::GameLink => {
                session.connection = None;
                session.disconnected_at = Some(Instant::now());
            }
        }
        self.1.send_replace(());
    }
    fn disconnect_all(&self) {
        self.2.disconnect_all();
        let now = Instant::now();
        let mut sessions = self.0.lock().expect("game sessions poisoned");
        let mut changed = false;
        for session in sessions.values_mut() {
            if let Some((_, _, stop)) = session.connection.take() {
                stop.cancel();
                session.disconnected_at = Some(now);
                changed = true;
            }
        }
        if changed {
            self.1.send_replace(());
        }
    }
    fn context(&self, id: Uuid) -> Result<Arc<GameRuntimeContext>, &'static str> {
        self.0
            .lock()
            .expect("game sessions poisoned")
            .get(&id)
            .map(|s| Arc::clone(&s.context))
            .ok_or("session not found")
    }
    fn update_context(&self, id: Uuid, new: GameRuntimeContext) -> Result<(), &'static str> {
        new.validate()?;
        let mut sessions = self.0.lock().expect("game sessions poisoned");
        let session = sessions.get_mut(&id).ok_or("session not found")?;
        if new.revision <= session.context.revision {
            return Err("game context revision must increase");
        }
        session.context = Arc::new(new);
        Ok(())
    }
    fn report_ptt(&self, id: Uuid, report: PttReport) -> Result<(), &'static str> {
        if report.cancelled && report.active {
            return Err("cancelled capture cannot be active");
        }
        let mut sessions = self.0.lock().expect("game sessions poisoned");
        let session = sessions.get_mut(&id).ok_or("session not found")?;
        if let Some(previous) = session.ptt {
            if previous.capture_id == report.capture_id && report.generation < previous.generation {
                return Err("stale capture generation");
            }
            if previous.capture_id != report.capture_id && previous.active {
                return Err("previous capture is still active");
            }
        }
        session.ptt = Some(report);
        Ok(())
    }
    fn report_playback(
        &self,
        id: Uuid,
        request_id: Uuid,
        report: PlaybackReport,
    ) -> Result<(), &'static str> {
        let mut sessions = self.0.lock().expect("game sessions poisoned");
        let session = sessions.get_mut(&id).ok_or("session not found")?;
        if let Some(previous) = session.playback.get(&request_id) {
            if previous.playback_id != report.playback_id {
                return Err("request already has playback identity");
            }
            if previous.phase != report.phase && previous.phase != PlaybackPhase::Started {
                return Err("playback already reached terminal state");
            }
            if previous.phase != report.phase && report.phase == PlaybackPhase::Started {
                return Err("playback cannot restart");
            }
        } else if report.phase != PlaybackPhase::Started {
            return Err("playback must start first");
        }
        session.playback.insert(request_id, report);
        Ok(())
    }
    fn snapshots(&self, id: Uuid) -> Value {
        let sessions = self.0.lock().expect("game sessions poisoned");
        let session = &sessions[&id];
        json!({
            "type":"session_state","session_id":id,
            "context_revision":session.context.revision,"ptt":session.ptt,
            "playback":session.playback.iter().map(|(request,report)|json!({"request_id":request,"report":report})).collect::<Vec<_>>(),
        })
    }
    fn request(&self, id: Uuid, request_id: Uuid) -> Option<RequestHandle> {
        self.0
            .lock()
            .expect("game sessions poisoned")
            .get(&id)?
            .receipts
            .values()
            .find_map(|(_, receipt)| match receipt {
                Receipt::Request(h) if h.id().0 == request_id => Some(h.clone()),
                _ => None,
            })
    }
    fn receipt(&self, id: Uuid, command: Uuid) -> Option<(Value, Receipt)> {
        self.0
            .lock()
            .expect("game sessions poisoned")
            .get(&id)?
            .receipts
            .get(&command)
            .cloned()
    }
    fn record(
        &self,
        id: Uuid,
        command: Uuid,
        fingerprint: Value,
        result: Receipt,
        max: usize,
    ) -> Result<(), &'static str> {
        let mut sessions = self.0.lock().expect("game sessions poisoned");
        let session = sessions.get_mut(&id).ok_or("session not found")?;
        if session.receipts.len() >= max {
            return Err("session receipt capacity reached");
        }
        session.receipts.insert(command, (fingerprint, result));
        Ok(())
    }
    async fn broadcast_settings(&self, settings: &crate::settings::SettingsSnapshot) {
        let sessions: Vec<_> = self
            .0
            .lock()
            .expect("game sessions poisoned")
            .iter()
            .filter_map(|(id, session)| {
                session.connection.as_ref().map(|_| (*id, session.protocol))
            })
            .collect();
        for (session, protocol) in sessions {
            let frame = match protocol {
                SessionProtocol::GameLink => {
                    game_settings_frame(settings, None, "game_settings_updated")
                }
                SessionProtocol::Unity => unity::settings_frame(settings),
                SessionProtocol::Observer => continue,
            };
            self.push(session, frame).await;
        }
    }
    async fn push(&self, id: Uuid, frame: Value) {
        let delivery = self
            .0
            .lock()
            .expect("game sessions poisoned")
            .get(&id)
            .and_then(|s| s.connection.as_ref())
            .map(|(_, output, disconnect)| (output.clone(), disconnect.clone()));
        if let Some((output, disconnect)) = delivery
            && output.try_send(frame).is_err()
        {
            disconnect.cancel();
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum GameEventKind {
    UnityEvent,
    GameStarted,
    GameAction,
    GameEnded,
    CharacterJoined,
    CharacterLeft,
    PlayerInactive,
    ProactiveOpportunity,
}
impl From<GameEventKind> for EventKind {
    fn from(kind: GameEventKind) -> Self {
        match kind {
            GameEventKind::UnityEvent => Self::UnityEvent,
            GameEventKind::GameStarted => Self::GameStarted,
            GameEventKind::GameAction => Self::GameAction,
            GameEventKind::GameEnded => Self::GameEnded,
            GameEventKind::CharacterJoined => Self::CharacterJoined,
            GameEventKind::CharacterLeft => Self::CharacterLeft,
            GameEventKind::PlayerInactive => Self::PlayerInactive,
            GameEventKind::ProactiveOpportunity => Self::ProactiveOpportunity,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct GameWorldEvent {
    event_id: Uuid,
    kind: GameEventKind,
    occurred_at_unix_ms: u64,
    #[serde(default)]
    actor: Option<String>,
    observers: BTreeSet<CharacterId>,
    payload: serde_json::Map<String, Value>,
}

fn world_event_operation_id(events: &[GameWorldEvent]) -> String {
    // Event identities survive client and Core session changes. Preserve batch order.
    let mut hash = Context::new(&SHA256);
    for event in events {
        hash.update(event.event_id.as_bytes());
    }
    format!("game-world:{}", STANDARD.encode(hash.finish().as_ref()))
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
enum GameCommand {
    Hello {},
    Resume {
        session_id: Uuid,
        session_token: Uuid,
    },
    Ping {},
    GetGameSettings {},
    BeginCameraObservation {
        descriptor: camera::CameraDescriptor,
    },
    CameraObservationChunk {
        upload_id: Uuid,
        frame_index: usize,
        offset: usize,
        data_base64: String,
    },
    CommitCameraObservation {
        upload_id: Uuid,
    },
    AbortCameraObservation {
        upload_id: Uuid,
    },
    GetMusicBeatStatus {},
    GetMusicBeats {
        request_id: Uuid,
        audio_path: String,
        #[serde(default)]
        track_name: String,
        #[serde(default = "default_beat_stream")]
        stream: bool,
        #[serde(default = "default_beat_confidence")]
        min_confidence: f32,
        #[serde(default = "default_beat_backend")]
        backend: BeatBackend,
    },
    CancelMusicBeats {
        request_id: Uuid,
    },
    PublishMessage {
        event_id: Uuid,
        occurred_at_unix_ms: u64,
        content: Value,
        character: CharacterId,
        #[serde(default)]
        audience: Option<ConversationAudience>,
    },
    PublishEvents {
        events: Vec<GameWorldEvent>,
    },
    Reply {
        character: CharacterId,
        message_id: Uuid,
        #[serde(default)]
        audience: Option<ConversationAudience>,
    },
    React {
        character: CharacterId,
        event_id: Uuid,
        #[serde(default)]
        instruction: String,
        #[serde(default)]
        audience: Option<ConversationAudience>,
    },
    Initiate {
        character: CharacterId,
        #[serde(default)]
        instruction: String,
        #[serde(default)]
        audience: Option<ConversationAudience>,
    },
    Cancel {
        request_id: Uuid,
    },
    UpdateContext {
        context: GameRuntimeContext,
    },
    ReportPtt {
        capture_id: Uuid,
        generation: u64,
        active: bool,
        #[serde(default)]
        cancelled: bool,
    },
    ReportPlayback {
        request_id: Uuid,
        playback_id: Uuid,
        phase: PlaybackPhase,
    },
    ReadAudioChunk {
        request_id: Uuid,
        offset: usize,
        length: usize,
    },
}
fn default_beat_stream() -> bool {
    true
}
fn default_beat_backend() -> BeatBackend {
    BeatBackend::Auto
}
fn default_beat_confidence() -> f32 {
    0.2
}

#[derive(Deserialize)]
struct Frame {
    command_id: Uuid,
    #[serde(flatten)]
    command: GameCommand,
}

fn game_settings_frame(
    snapshot: &crate::settings::SettingsSnapshot,
    command_id: Option<Uuid>,
    kind: &str,
) -> Value {
    let voice = &snapshot.values.voice;
    json!({"type":kind,"command_id":command_id,"revision":snapshot.revision,"voice":{"enabled":voice.in_game,"volume":voice.volume,"profile":voice.voice},"game_camera":snapshot.values.capture.effective_game_camera(),"requests":{"ignore_requests":snapshot.values.game_link.ignore_requests}})
}

fn error(command_id: Option<Uuid>, code: &str, reason: impl std::fmt::Display) -> Value {
    json!({"type":"error", "command_id":command_id, "code":code, "error":reason.to_string()})
}
fn request_frame(snapshot: &crate::request::RequestSnapshot, session_id: Uuid) -> Value {
    let mut frame = crate::request_wire::status_with_audio(snapshot, false);
    frame["session_id"] = json!(session_id);
    frame["type"] = json!(match &snapshot.state {
        RequestState::Cancelled => "request_cancelled",
        RequestState::Finished(
            crate::request::RequestOutcome::TextGenerationFailed(_)
            | crate::request::RequestOutcome::InternalError(_),
        ) => "request_failed",
        RequestState::Finished(_) => "request_completed",
        _ => "request_updated",
    });
    if let RequestState::Finished(
        RequestOutcome::Success(response) | RequestOutcome::VoiceGenerationFailed { response, .. },
    ) = &snapshot.state
    {
        frame["segments"] = json!(response.segments.as_ref());
        if let Some(audio) = &response.audio {
            let hash = digest(&SHA256, &audio.bytes);
            let sha = hash
                .as_ref()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>();

            frame["audio_asset"] = json!({"request_id":snapshot.metadata.id.0,"format":"wave","size_bytes":audio.bytes.len(),"sha256":sha});
        }
    }
    frame
}

/// Opt-in Beat Sync scope for a game session. No arbitrary file paths can be
/// opened outside the canonical music root. Default GameLink has no Beat Sync.
#[derive(Clone)]
pub struct GameBeatConfig {
    pub media_root: PathBuf,
    pub cache_root: PathBuf,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BeatCacheView {
    pub cache_root: PathBuf,
    pub media_root: Option<PathBuf>,
    pub enabled: bool,
    pub ready: bool,
    pub stats: crate::music::BeatCacheStats,
}

enum BeatScope {
    Fixed(crate::settings::BeatSettings),
    Profile(Arc<crate::settings::SettingsOwner>),
}

struct GameBeatService {
    scope: BeatScope,
    runtime: BeatRuntime,
    native: Option<Arc<crate::ai_runtime::native_service::AiHubNativeService>>,
    permits: Arc<Semaphore>,
    indexing: Mutex<()>,
}

impl GameBeatService {
    fn new(config: GameBeatConfig) -> io::Result<Self> {
        let root = Self::canonical_root(&config.media_root)?;
        Ok(Self::with_scope(
            BeatScope::Fixed(crate::settings::BeatSettings {
                media_root: Some(root),
                enabled: config.enabled,
            }),
            config.cache_root,
        ))
    }

    fn with_scope(scope: BeatScope, cache_root: PathBuf) -> Self {
        Self {
            scope,
            runtime: BeatRuntime::new(BeatCache::new(cache_root)),
            native: None,
            permits: Arc::new(Semaphore::new(2)),
            indexing: Mutex::new(()),
        }
    }

    fn settings(&self) -> io::Result<crate::settings::BeatSettings> {
        match &self.scope {
            BeatScope::Fixed(value) => Ok(value.clone()),
            BeatScope::Profile(owner) => owner
                .snapshot::<crate::settings::BeatSettings>()
                .map(|v| v.value)
                .map_err(io::Error::other),
        }
    }

    fn canonical_root(path: &Path) -> io::Result<PathBuf> {
        let root = std::fs::canonicalize(path)?;
        if !root.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "music root is not a directory",
            ));
        }
        Ok(root)
    }

    fn root(settings: &crate::settings::BeatSettings) -> io::Result<PathBuf> {
        if !settings.enabled {
            return Err(io::Error::other("Beat Sync is disabled"));
        }
        Self::canonical_root(
            settings
                .media_root
                .as_deref()
                .ok_or_else(|| io::Error::other("music directory is not configured"))?,
        )
    }

    fn backend(&self, requested: BeatBackend) -> BeatBackend {
        if matches!(&self.scope, BeatScope::Profile(_)) && requested == BeatBackend::Auto {
            if self.beat_this_installed() {
                BeatBackend::BeatThis
            } else {
                BeatBackend::Dsp
            }
        } else {
            requested
        }
    }

    fn beat_this_installed(&self) -> bool {
        self.native
            .as_ref()
            .is_some_and(|native| native.beat_worker_installed())
    }

    async fn analyze_beat_this(
        &self,
        media: Vec<u8>,
        confidence: f32,
        stop: &CancellationToken,
        settings: &crate::settings::BeatSettings,
    ) -> Result<crate::music::BeatTimeline, String> {
        let native = self
            .native
            .as_ref()
            .ok_or("Beat This backend is unavailable")?;
        if self.changed(settings) {
            return Err("Beat analysis cancelled".into());
        }
        let result = self
            .runtime
            .analyze_beat_this(native, media, confidence, stop)
            .await;
        if self.changed(settings) {
            return Err("Beat analysis cancelled".into());
        }
        result
    }

    fn changed(&self, expected: &crate::settings::BeatSettings) -> bool {
        self.settings().as_ref().map_or(true, |v| v != expected)
    }

    fn view(&self) -> io::Result<BeatCacheView> {
        let settings = self.settings()?;
        Ok(BeatCacheView {
            cache_root: self.runtime.cache.root().to_owned(),
            ready: Self::root(&settings).is_ok(),
            enabled: settings.enabled,
            media_root: settings.media_root,
            stats: self.runtime.cache.stats()?,
        })
    }

    fn index(
        &self,
        cancel: &CancellationToken,
        lifetime: &CancellationToken,
        progress: impl FnMut(crate::music::batch::BatchSummary),
    ) -> Result<crate::music::batch::BatchSummary, String> {
        let _index = self
            .indexing
            .try_lock()
            .map_err(|_| "Beat indexing already in progress")?;
        let _permit = self
            .permits
            .clone()
            .try_acquire_owned()
            .map_err(|_| "Beat Sync is busy")?;
        let settings = self.settings().map_err(|e| e.to_string())?;
        let root = Self::root(&settings).map_err(|e| e.to_string())?;
        let job = MusicJob {
            request_id: "index",
            track_name: "",
            audio_path: "",
            stream: false,
            min_confidence: 0.0,
            backend: BeatBackend::Dsp,
            enabled: true,
        };
        self.runtime
            .index_wav_directory(
                &root,
                &job,
                &|| cancel.is_cancelled() || lifetime.is_cancelled() || self.changed(&settings),
                progress,
            )
            .map_err(|e| e.to_string())
    }

    fn resolve_source(root: &Path, source: &str) -> io::Result<PathBuf> {
        let path = Path::new(source);
        let candidate = if path.is_absolute() {
            path.to_path_buf()
        } else {
            root.join(path)
        };
        let resolved = std::fs::canonicalize(candidate)?;
        if !resolved.starts_with(root)
            || !resolved.is_file()
            || resolved
                .extension()
                .is_none_or(|ext| !ext.eq_ignore_ascii_case("wav"))
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "music source is not an allowed WAV",
            ));
        }
        Ok(resolved)
    }
}

pub struct GameLinkLifecycle {
    listener: TcpListener,
    config: GameLinkConfig,
    sessions: Arc<Sessions>,
    beats: Option<Arc<GameBeatService>>,
    lifetime: CancellationToken,
}
impl Drop for GameLinkLifecycle {
    fn drop(&mut self) {
        self.lifetime.cancel();
        self.sessions.disconnect_all();
    }
}
pub(crate) struct GameLinkServices {
    pub(crate) presets: Arc<crate::generation::PresetCatalog>,
    pub(crate) generator: Arc<crate::generation::ResponseGenerator>,
    pub(crate) desktop: desktop::Hub,
    pub(crate) settings: Arc<crate::settings::SettingsOwner>,
    pub(crate) timeline: Arc<Mutex<crate::timeline::SessionTimeline>>,
    pub(crate) timeline_assets: Option<Arc<crate::timeline::storage::assets::TimelineAssetStore>>,
    pub(crate) chat: Arc<crate::request::ChatApiState>,
    pub(crate) speech_capture: crate::presentation::speech_capture::SharedSpeechCapture,
}

impl GameLinkLifecycle {
    pub async fn bind(config: GameLinkConfig) -> io::Result<(Self, GameLinkHandle)> {
        Self::bind_with_beats(config, None).await
    }

    pub async fn bind_with_beats(
        config: GameLinkConfig,
        music: Option<GameBeatConfig>,
    ) -> io::Result<(Self, GameLinkHandle)> {
        let beats = music.map(GameBeatService::new).transpose()?.map(Arc::new);
        Self::bind_service(config, beats).await
    }

    pub(crate) async fn bind_profile_beats(
        config: GameLinkConfig,
        cache: PathBuf,
        owner: Arc<crate::settings::SettingsOwner>,
        native: Option<Arc<crate::ai_runtime::native_service::AiHubNativeService>>,
    ) -> io::Result<(Self, GameLinkHandle)> {
        let mut service = GameBeatService::with_scope(BeatScope::Profile(owner), cache);
        service.native = native;
        Self::bind_service(config, Some(Arc::new(service))).await
    }

    async fn bind_service(
        config: GameLinkConfig,
        beats: Option<Arc<GameBeatService>>,
    ) -> io::Result<(Self, GameLinkHandle)> {
        if !config.bind.ip().is_loopback() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "GameLink requires a loopback bind address",
            ));
        }
        let listener = TcpListener::bind(config.bind).await?;
        let address = listener.local_addr()?;
        let sessions = Arc::new(Sessions::default());
        let lifetime = CancellationToken::new();
        Ok((
            Self {
                listener,
                config,
                sessions: Arc::clone(&sessions),
                beats: beats.clone(),
                lifetime: lifetime.clone(),
            },
            GameLinkHandle {
                address,
                sessions,
                beats,
                lifetime,
            },
        ))
    }
    pub(crate) async fn run_with_api(
        self,
        stop: CancellationToken,
        api: Arc<GameLinkServices>,
    ) -> io::Result<()> {
        let mut settings_updates = api.settings.observe().map_err(io::Error::other)?;
        let mut connection_epoch = self.lifetime.child_token();
        let mut settings_revision = {
            let initial = settings_updates.borrow_and_update();
            if !initial.values.game_link.enabled {
                connection_epoch.cancel();
            }
            initial.revision
        };
        let mut connections = JoinSet::new();
        let permits = Arc::new(Semaphore::new(self.config.max_connections.max(1)));
        let camera_validation = Arc::new(Semaphore::new(2));
        let outcome = async {
        loop {
            tokio::select! {
                biased;
                _ = stop.cancelled() => break,
                changed = settings_updates.changed() => {
                    if changed.is_err() { break; }
                    let settings = settings_updates.borrow_and_update().clone();
                    if settings.closed { break; }
                    // Persistence notifications share the same watch channel as edits.
                    if settings.revision == settings_revision { continue; }
                    settings_revision = settings.revision;
                    if !settings.values.game_link.enabled || settings.values.game_link.ignore_requests {
                        self.sessions.2.revoke_tasks();
                    }
                    if settings.values.game_link.enabled {
                        if connection_epoch.is_cancelled() { connection_epoch = self.lifetime.child_token(); }
                        self.sessions.broadcast_settings(&settings).await;
                    } else {
                        connection_epoch.cancel();
                        self.sessions.disconnect_all();
                    }
                },
                result = connections.join_next(), if !connections.is_empty() => { let _ = result; },
                accepted = self.listener.accept() => {
                    let (stream,_) = accepted?;
                    if connection_epoch.is_cancelled() || !api.settings.snapshot_all().is_ok_and(|s| s.values.game_link.enabled) {
                        drop(stream);
                        continue;
                    }
                    let Ok(permit) = Arc::clone(&permits).try_acquire_owned() else {
                        drop(stream);
                        continue;
                    };
                    let sessions = Arc::clone(&self.sessions);
                    let api = Arc::clone(&api);
                    let config = self.config;
                    let connection_stop = connection_epoch.child_token();
                    let beats = self.beats.clone();
                    let camera_validation = Arc::clone(&camera_validation);
                    connections.spawn(async move { let _permit = permit; let _ = client(stream,config,sessions,api,connection_stop,beats,camera_validation).await; });
                }
            }
        }
        Ok::<(), io::Error>(())
        }.await;
        self.lifetime.cancel();
        self.sessions.2.shutdown();
        connections.abort_all();
        while connections.join_next().await.is_some() {}
        self.sessions.disconnect_all();
        outcome
    }
}

struct ConnectionLease {
    sessions: Arc<Sessions>,
    connection: Uuid,
    session: Option<Uuid>,
    stop: CancellationToken,
}
impl ConnectionLease {
    fn clear(&mut self) {
        if let Some(session) = self.session.take() {
            self.sessions.clear(session, self.connection);
        }
    }
}
impl Drop for ConnectionLease {
    fn drop(&mut self) {
        self.stop.cancel();
        self.clear();
    }
}

async fn write_connection<W: AsyncWrite + Unpin>(
    mut write: W,
    mut rx: mpsc::Receiver<Value>,
    writer_stop: CancellationToken,
    writer_finish: CancellationToken,
    unity: Option<unity::OutputGuard>,
) -> io::Result<()> {
    let _disconnect = writer_stop.clone().drop_guard();
    loop {
        let frame = tokio::select! {
            biased;
            _ = writer_stop.cancelled() => break,
            _ = writer_finish.cancelled(), if !rx.is_closed() => { rx.close(); continue; },
            value = rx.recv() => match value { Some(value) => value, None => break },
        };
        let frame = match &unity {
            Some(guard) => match guard.validate(frame) {
                Some(frame) => frame,
                None => continue,
            },
            None => frame,
        };
        let mut bytes = serde_json::to_vec(&frame).map_err(io::Error::other)?;
        bytes.push(b'\n');
        tokio::select! {
            biased;
            _ = writer_stop.cancelled() => break,
            result = write.write_all(&bytes) => result?,
        }
    }
    Ok(())
}

async fn client(
    stream: TcpStream,
    config: GameLinkConfig,
    sessions: Arc<Sessions>,
    api: Arc<GameLinkServices>,
    stop: CancellationToken,
    beats: Option<Arc<GameBeatService>>,
    camera_validation: Arc<Semaphore>,
) -> io::Result<()> {
    let connection = Uuid::new_v4();
    let beat_jobs = Arc::new(Mutex::new(HashMap::<Uuid, CancellationToken>::new()));
    let (read, write) = stream.into_split();
    let (tx, rx) = mpsc::channel::<Value>(config.outbound_capacity.max(1));
    let connection_stop = stop.child_token();
    let mut lease = ConnectionLease {
        sessions: Arc::clone(&sessions),
        connection,
        session: None,
        stop: connection_stop.clone(),
    };
    let writer_stop = connection_stop.clone();
    let finish = CancellationToken::new();
    let writer_finish = finish.clone();
    let output_guard = unity::OutputGuard::new(connection, &sessions.2, &api);
    let mut writer = tokio::spawn(write_connection(
        write,
        rx,
        writer_stop,
        writer_finish,
        Some(output_guard.clone()),
    ));
    let mut reader = BufReader::new(read);
    let mut camera_upload: Option<camera::Upload> = None;
    let mut unity = None;
    let mut partial_line = Vec::new();
    let deadline = tokio::time::Instant::now() + config.handshake_timeout;
    let result = async {
        loop {
            let camera_deadline = camera_upload.as_ref().map(|upload| upload.deadline).unwrap_or(deadline);
            let limit = if unity.is_some() {
                config.max_command_bytes.max(unity::MAX_COMMAND_BYTES)
            } else {
                config.max_command_bytes
            };
            let line = tokio::select! {
                biased;
                _ = stop.cancelled() => break,
                _ = connection_stop.cancelled() => break,
                _ = tokio::time::sleep_until(deadline), if lease.session.is_none() => {
                    tx.send(error(None,"handshake_timeout","game session handshake timed out")).await.map_err(io::Error::other)?;
                    break;
                },
                _ = tokio::time::sleep_until(camera_deadline), if camera_upload.is_some() => {
                    let upload_id = camera_upload.take().expect("active upload").id;
                    tx.send(json!({"type":"camera_upload_expired","upload_id":upload_id})).await.map_err(io::Error::other)?;
                    continue;
                },
                incoming = read_bounded_line(&mut reader, &mut partial_line, limit) => match incoming {
                    Ok(Some(line)) => line,
                    Ok(None) => break,
                    Err(e) if e.kind() == io::ErrorKind::InvalidData && e.to_string().contains("exceeds configured limit") => {
                        tx.send(error(None,"command_too_large",e)).await.map_err(io::Error::other)?;
                        break;
                    },
                    Err(e) => return Err(e),
                },
            };
            if !api.settings.snapshot_all().is_ok_and(|s| s.values.game_link.enabled) {
                break;
            }
            if unity.is_some() || lease.session.is_none() && unity::is_unity_frame(&line) {
                if unity.is_none() && desktop::requested(&line) {
                    return desktop::serve(&line, &mut reader, &lease, &api, &config, &tx).await;
                }
                let unity = unity.get_or_insert_with(|| {
                    output_guard.enable();
                    unity::Connection::default()
                });
                unity.handle(&line, &mut lease, &api, &config, beats.as_ref(), &tx).await?;
                continue;
            }
            let frame: Frame = match serde_json::from_str(&line) {
                Ok(frame) => frame,
                Err(e) => { tx.send(error(None,"invalid_command",e)).await.map_err(io::Error::other)?; continue; }
            };
            let id = frame.command_id;
            match frame.command {
                GameCommand::Hello {} => {
                    if lease.session.is_some() { tx.send(error(Some(id),"already_connected","session already established")).await.map_err(io::Error::other)?; continue; }
                    match sessions.create(connection,tx.clone(),connection_stop.clone(),config.max_sessions,config.disconnected_session_ttl,SessionProtocol::GameLink) {
                        Ok((session,token)) => { lease.session=Some(session); tx.send(json!({"type":"hello_ack","command_id":id,"session_id":session,"session_token":token})).await.map_err(io::Error::other)?; },
                        Err(e)=>tx.send(error(Some(id),"capacity",e)).await.map_err(io::Error::other)?,
                    }
                }
                GameCommand::Resume {session_id: target, session_token} => {
                    if lease.session.is_some() { tx.send(error(Some(id),"already_connected","session already established")).await.map_err(io::Error::other)?; continue; }
                    match sessions.resume(target,session_token,connection,tx.clone(),connection_stop.clone(),config.disconnected_session_ttl).await {
                        Err(e) => tx.send(error(Some(id),"session_denied",e)).await.map_err(io::Error::other)?,
                        Ok(handles) => {
                            lease.session=Some(target);
                            tx.send(json!({"type":"session_resumed","command_id":id,"session_id":target,"requests":handles.len()})).await.map_err(io::Error::other)?;
                            tx.send(sessions.snapshots(target)).await.map_err(io::Error::other)?;
                            for handle in handles { tx.send(request_frame(&handle.snapshot(),target)).await.map_err(io::Error::other)?; }
                        }
                    }
                }
                GameCommand::Ping {} => { tx.send(json!({"type":"pong","command_id":id})).await.map_err(io::Error::other)?; }
                command => {
                    let Some(session) = lease.session else { tx.send(error(Some(id),"hello_required","establish or resume game session first")).await.map_err(io::Error::other)?; continue; };
                    // Core serializes ownership transfer and command side-effects for one session.
                    // The gate spans owner validation, replay lookup, dispatch and receipt commit.
                    let gate = sessions.command_gate(session).ok_or_else(|| io::Error::other("session not found"))?;
                    let _admission = gate.lock().await;
                    if !api.settings.snapshot_all().is_ok_and(|s| s.values.game_link.enabled) { break; }
                    if !sessions.is_active(session, connection) {
                        tx.send(error(Some(id),"session_replaced","another connection owns this session")).await.map_err(io::Error::other)?;
                        break;
                    }
                    if camera_upload.as_ref().is_some_and(|upload| upload.deadline <= tokio::time::Instant::now()) {
                        camera_upload = None;
                    }
                    let fingerprint = if matches!(&command, GameCommand::CameraObservationChunk { .. }) {
                        Value::Null
                    } else { serde_json::to_value(&command).map_err(io::Error::other)? };
                    if let Some((previous,receipt)) = sessions.receipt(session,id) {
                        if previous != fingerprint { tx.send(error(Some(id),"command_id_conflict","command ID has different payload")).await.map_err(io::Error::other)?; }
                        else { match receipt {
                            Receipt::Published(event)=> tx.send(json!({"type":"published","command_id":id,"event_id":event.0,"replayed":true})).await.map_err(io::Error::other)?,
                            Receipt::CameraObservation(event)=>tx.send(json!({"type":"camera_observation_published","command_id":id,"event_id":event.0,"replayed":true})).await.map_err(io::Error::other)?,
                            Receipt::Events(events)=> tx.send(json!({"type":"events_published","command_id":id,"event_ids":events.iter().map(|e|e.0).collect::<Vec<_>>(),"replayed":true})).await.map_err(io::Error::other)?,
                            Receipt::Request(handle)=> { tx.send(json!({"type":"request_accepted","command_id":id,"request_id":handle.id().0,"replayed":true})).await.map_err(io::Error::other)?; tx.send(request_frame(&handle.snapshot(),session)).await.map_err(io::Error::other)?; },
                            Receipt::Ack(frame)=>tx.send(frame).await.map_err(io::Error::other)?,
                        }}
                        continue;
                    }
                    match command {
                        GameCommand::BeginCameraObservation { descriptor } => {
                            let result = (|| -> Result<Uuid, String> {
                                if api.timeline_assets.is_none() { return Err("Timeline asset owner unavailable".into()); }
                                sessions.can_record(session,config.max_requests_per_session)?;
                                let settings = api.settings.snapshot_all().map_err(|e| e.to_string())?;
                                descriptor.validate(settings.values.capture.effective_game_camera(), settings.revision)?;
                                let timeline = api.timeline.lock().map_err(|_| "timeline poisoned")?;
                                let admission = timeline.admission(descriptor.character, timeline.selection()).map_err(|e| e.to_string())?;
                                if let Some(upload) = &camera_upload {
                                    if upload.descriptor == descriptor && upload.admission == admission {
                                        return Ok(upload.id);
                                    }
                                    return Err("another camera upload is active; abort it first".into());
                                }
                                let upload = camera::Upload::new(descriptor, admission);
                                let upload_id = upload.id;
                                camera_upload = Some(upload);
                                Ok(upload_id)
                            })();
                            let response = match result {
                                Ok(upload_id) => json!({"type":"camera_observation_ready","command_id":id,"upload_id":upload_id,"max_chunk_bytes":camera::MAX_CHUNK_BYTES}),
                                Err(reason) => error(Some(id),"camera_rejected",reason),
                            };
                            tx.send(response).await.map_err(io::Error::other)?;
                        }
                        GameCommand::CameraObservationChunk {upload_id,frame_index,offset,data_base64} => {
                            let result = camera_upload.as_mut().filter(|upload|upload.id==upload_id)
                                .ok_or("unknown camera upload").and_then(|upload|upload.chunk(frame_index,offset,&data_base64));
                            let response = match result {
                                Ok(next_offset)=>json!({"type":"camera_chunk_accepted","command_id":id,"upload_id":upload_id,"frame_index":frame_index,"next_offset":next_offset}),
                                Err(reason)=>error(Some(id),"camera_chunk_rejected",reason),
                            };
                            tx.send(response).await.map_err(io::Error::other)?;
                        }
                        GameCommand::AbortCameraObservation { upload_id } => {
                            let response = if camera_upload.as_ref().is_some_and(|upload|upload.id==upload_id) {
                                camera_upload=None;
                                json!({"type":"camera_observation_aborted","command_id":id,"upload_id":upload_id})
                            } else {error(Some(id),"camera_rejected","unknown camera upload")};
                            tx.send(response).await.map_err(io::Error::other)?;
                        }
                        GameCommand::CommitCameraObservation { upload_id } => {
                            let result = async {
                                sessions.can_record(session,config.max_requests_per_session)?;
                                let upload = camera_upload.as_ref().filter(|upload|upload.id==upload_id).ok_or("unknown camera upload")?;
                                if !upload.complete() { return Err("camera upload incomplete".into()); }
                                let settings = api.settings.snapshot_all().map_err(|e|e.to_string())?;
                                upload.descriptor.validate(settings.values.capture.effective_game_camera(),settings.revision)?;
                                let admission = upload.admission;
                                let descriptor = upload.descriptor.clone();
                                api.timeline.lock().map_err(|_|"timeline poisoned")?.assert_admission(descriptor.character,admission).map_err(|e|e.to_string())?;
                                let assets = api.timeline_assets.clone().ok_or("Timeline asset owner unavailable")?;
                                let permit = Arc::clone(&camera_validation).try_acquire_owned().map_err(|_|"camera validation busy; retry commit")?;
                                let upload = camera_upload.take().expect("validated upload");
                                let deadline = upload.deadline;
                                let observation = tokio::task::spawn_blocking(move || { let _permit = permit; upload.into_observation(&assets,session) }).await.map_err(|e|e.to_string())??;
                                if tokio::time::Instant::now() >= deadline { return Err("camera upload expired".into()); }
                                if connection_stop.is_cancelled() { return Err("game connection closed".into()); }
                                let settings = api.settings.snapshot_all().map_err(|e|e.to_string())?;
                                descriptor.validate(settings.values.capture.effective_game_camera(),settings.revision)?;
                                let mut timeline = api.timeline.lock().map_err(|_|"timeline poisoned")?;
                                let head = timeline.anchor().through;
                                let fact = timeline.publish_camera_observation(admission,observation).map_err(|e|e.to_string())?;
                                Ok::<_,String>((fact.draft.id,fact.sequence<=head))
                            }.await;
                            let response = match result {
                                Ok((event,replayed))=>{
                                    sessions.record(session,id,fingerprint,Receipt::CameraObservation(event),config.max_requests_per_session).map_err(io::Error::other)?;
                                    json!({"type":"camera_observation_published","command_id":id,"event_id":event.0,"replayed":replayed})
                                }
                                Err(reason)=>error(Some(id),"camera_rejected",reason),
                            };
                            tx.send(response).await.map_err(io::Error::other)?;
                        }
                        GameCommand::PublishMessage {event_id,occurred_at_unix_ms,content,character,audience} => {
                            if let Err(reason) = sessions.can_record(session,config.max_requests_per_session) {
                                tx.send(error(Some(id),"capacity",reason)).await.map_err(io::Error::other)?;
                                continue;
                            }
                            let mut message = ConversationMessage::new(event_id.to_string(),ConversationSpeaker::Player,content,[character]);
                            message.id=EventId(event_id);
                            message.occurred_at_unix_ms=occurred_at_unix_ms;
                            message.audience=audience.unwrap_or_else(|| ConversationAudience::player_to(character));
                            if !message.audience.seen_by.contains(&character) {
                                tx.send(error(Some(id),"invalid_audience","selected respondent did not witness the player message")).await.map_err(io::Error::other)?;
                                continue;
                            }
                            match api.chat.publish_conversation_message(message) {
                                Err(e)=>tx.send(error(Some(id),"publish_failed",e)).await.map_err(io::Error::other)?,
                                Ok(event)=>match sessions.record(session,id,fingerprint,Receipt::Published(event),config.max_requests_per_session) {
                                    Err(e)=>tx.send(error(Some(id),"capacity",e)).await.map_err(io::Error::other)?,
                                    Ok(())=>tx.send(json!({"type":"published","command_id":id,"event_id":event.0,"replayed":false})).await.map_err(io::Error::other)?,
                                }
                            }
                        }
                        GameCommand::PublishEvents {events} => {
                            if events.is_empty() || events.len() > config.max_events_per_batch {
                                tx.send(error(Some(id),"invalid_events","invalid event batch size")).await.map_err(io::Error::other)?;
                                continue;
                            }
                            if events.iter().any(|e| e.observers.is_empty() || e.observers.len()>9 || e.actor.as_deref().is_some_and(|a|a.len()>256)) {
                                tx.send(error(Some(id),"invalid_events","invalid event observers or actor")).await.map_err(io::Error::other)?;
                                continue;
                            }
                            if let Err(reason) = sessions.can_record(session,config.max_requests_per_session) {
                                tx.send(error(Some(id),"capacity",reason)).await.map_err(io::Error::other)?;
                                continue;
                            }
                            let operation_id = world_event_operation_id(&events);
                            let batch = SemanticBatch::new(operation_id, events.into_iter().map(|e| {
                                SemanticEvent {
                                    id: EventId(e.event_id), kind: e.kind.into(), actor: e.actor,
                                    observers: e.observers, payload: e.payload,
                                    occurred_at_unix_ms: e.occurred_at_unix_ms,
                                }
                            }).collect());
                            let result = api.timeline.lock().map_err(|_| io::Error::other("timeline poisoned"))
                                .and_then(|mut timeline| {
                                    let selected = timeline.selection();
                                    let head = timeline.anchor().through;
                                    let facts = timeline.ingest_semantic_events(selected,batch).map_err(io::Error::other)?;
                                    let replayed = facts.iter().all(|fact| fact.sequence <= head);
                                    Ok((facts, replayed))
                                });
                            match result {
                                Err(e)=> tx.send(error(Some(id),"publish_failed",e)).await.map_err(io::Error::other)?,
                                Ok((facts, replayed))=> {
                                    let ids = facts.into_iter().map(|f| f.draft.id).collect::<Vec<_>>();
                                    sessions.record(session,id,fingerprint,Receipt::Events(ids.clone()),config.max_requests_per_session).map_err(io::Error::other)?;
                                    tx.send(json!({"type":"events_published","command_id":id,"event_ids":ids.iter().map(|e|e.0).collect::<Vec<_>>(),"replayed":replayed})).await.map_err(io::Error::other)?;
                                }
                            }
                        }
                        GameCommand::Reply {character,message_id,..} | GameCommand::React {character,event_id:message_id,..} => {
                            if let Err(reason) = sessions.can_record(session,config.max_requests_per_session) {
                                tx.send(error(Some(id),"capacity",reason)).await.map_err(io::Error::other)?;
                                continue;
                            }
                            let source = RequestSource::Game(session);
                            let game_context = sessions.context(session).map_err(io::Error::other)?;
                            let result = match command {
                                GameCommand::Reply {audience,..} => api.chat.send(ReplyRequest::new(character,EventId(message_id),source)
                                    .with_audience(audience.unwrap_or_else(|| ConversationAudience::private_to(character)))
                                    .with_game_context(Arc::clone(&game_context))),
                                GameCommand::React {instruction,audience,..} => api.chat.send(ReactRequest::new(character,EventId(message_id),instruction,source)
                                    .with_audience(audience.unwrap_or_else(|| ConversationAudience::private_to(character)))
                                    .with_game_context(game_context)),
                                _=> unreachable!(),
                            };
                            accept_request(result,session,id,fingerprint,config.max_requests_per_session,&sessions,&tx).await?;
                        }
                        GameCommand::Initiate {character,instruction,audience} => {
                            if let Err(reason) = sessions.can_record(session,config.max_requests_per_session) {
                                tx.send(error(Some(id),"capacity",reason)).await.map_err(io::Error::other)?;
                                continue;
                            }
                            let request = InitiateRequest::new(character,instruction,RequestSource::Game(session))
                                .with_audience(audience.unwrap_or_else(|| ConversationAudience::private_to(character)))
                                .with_game_context(sessions.context(session).map_err(io::Error::other)?);
                            accept_request(api.chat.send(request),session,id,fingerprint,config.max_requests_per_session,&sessions,&tx).await?;
                        }
                        GameCommand::Cancel {request_id} => {
                            let handle = sessions.0.lock().expect("game sessions poisoned").get(&session).and_then(|s| s.receipts.values().find_map(|(_,receipt)| match receipt {Receipt::Request(h) if h.id().0==request_id=>Some(h.clone()),_=>None}));
                            match handle {
                                Some(h)=>tx.send(json!({"type":"cancel_ack","command_id":id,"request_id":request_id,"result":format!("{:?}",h.cancel())})).await.map_err(io::Error::other)?,
                                None=>tx.send(error(Some(id),"ownership_denied","request is not owned by game session")).await.map_err(io::Error::other)?,
                            }
                        }
                        GameCommand::GetMusicBeatStatus {} => {
                            let settings = beats.as_ref().and_then(|service| service.settings().ok());
                            let root = settings.as_ref().and_then(|v| GameBeatService::root(v).ok());
                            let enabled = root.is_some();
                            let root = root.map(|p| p.to_string_lossy().to_string());
                            let beat_this = beats.as_ref().is_some_and(|service| service.beat_this_installed());
                            let available = if beat_this { vec!["dsp", "beat_this"] } else { vec!["dsp"] };
                            let unavailable = if beat_this { vec!["librosa"] } else { vec!["beat_this", "librosa"] };
                            tx.send(json!({
                                "type":"music_beats_status",
                                "command_id":id,
                                "enabled":enabled,
                                "available_backends":available,
                                "unavailable_backends":unavailable,
                                "model_loaded":false,
                                "max_source_bytes":crate::music::runtime::MAX_SOURCE_BYTES,
                                "media_root":root,
                            })).await.map_err(io::Error::other)?;
                        }
                        GameCommand::GetMusicBeats { request_id, audio_path, track_name, stream, min_confidence, backend } => {
                            let Some(service) = &beats else {
                                tx.send(error(Some(id),"beat_disabled","Beat Sync is not configured")).await.map_err(io::Error::other)?;
                                continue;
                            };
                            let settings = match service.settings() {
                                Ok(value) => value,
                                Err(reason) => { tx.send(error(Some(id),"beat_disabled",reason)).await.map_err(io::Error::other)?; continue; }
                            };
                            let root = match GameBeatService::root(&settings) {
                                Ok(root) => root,
                                Err(reason) => { tx.send(error(Some(id),"beat_disabled",reason)).await.map_err(io::Error::other)?; continue; }
                            };
                            let backend = service.backend(backend);
                            if !min_confidence.is_finite() || !(0.0..=1.0).contains(&min_confidence) {
                                tx.send(error(Some(id),"invalid_confidence","min_confidence must be within [0,1]")).await.map_err(io::Error::other)?;
                                continue;
                            }
                            let path = match GameBeatService::resolve_source(&root, &audio_path) {
                                Ok(path) => path,
                                Err(reason) => {
                                    tx.send(error(Some(id),"music_source_denied",reason)).await.map_err(io::Error::other)?;
                                    continue;
                                }
                            };
                            if let Err(reason) = sessions.can_record(session, config.max_requests_per_session) {
                                tx.send(error(Some(id),"capacity",reason)).await.map_err(io::Error::other)?;
                                continue;
                            }
                            if beat_jobs.lock().expect("beat jobs poisoned").contains_key(&request_id) {
                                tx.send(error(Some(id),"beat_request_conflict","beat request ID is already active")).await.map_err(io::Error::other)?;
                                continue;
                            }
                            let permit = match service.permits.clone().try_acquire_owned() {
                                Ok(permit) => permit,
                                Err(_) => {
                                    tx.send(error(Some(id),"beat_busy","maximum concurrent beat jobs reached")).await.map_err(io::Error::other)?;
                                    continue;
                                }
                            };
                            let ack = json!({"type":"music_beats_accepted","command_id":id,"request_id":request_id});
                            if let Err(reason) = sessions.record(session,id,fingerprint,Receipt::Ack(ack.clone()),config.max_requests_per_session) {
                                tx.send(error(Some(id),"capacity",reason)).await.map_err(io::Error::other)?;
                                continue;
                            }
                            let token = connection_stop.child_token();
                            beat_jobs.lock().expect("beat jobs poisoned").insert(request_id, token.clone());
                            tx.send(ack).await.map_err(io::Error::other)?;
                            let jobs = Arc::clone(&beat_jobs);
                            let runtime = Arc::clone(service);
                            let output = tx.clone();
                            if backend == BeatBackend::BeatThis {
                                tokio::spawn(async move {
                                    let _permit = permit;
                                    let request_id_string = request_id.to_string();
                                    let job = MusicJob {
                                        request_id: &request_id_string, track_name: &track_name,
                                        audio_path: &audio_path, stream, min_confidence, backend, enabled: true,
                                    };
                                    let identity = json!({"request_id":request_id,"track_name":track_name,"audio_path":audio_path});
                                    let mut started = identity.clone();
                                    started["stream"] = json!(stream);
                                    let _ = output.send(json!({"type":"music_beats_job_started","body":started})).await;
                                    let media = tokio::task::spawn_blocking(move || BeatRuntime::read_source(&path)).await;
                                    let result = match media {
                                        Ok(Ok(bytes)) => runtime.analyze_beat_this(bytes, min_confidence, &token, &settings).await,
                                        Ok(Err(error)) => Err(error.to_string()),
                                        Err(error) => Err(error.to_string()),
                                    };
                                    match result {
                                        Ok(timeline) => {
                                            let mut frames = Vec::new();
                                            BeatRuntime::emit_timeline(&job, timeline, |frame| frames.push(frame));
                                            for frame in frames {
                                                if output.send(frame).await.is_err() { break; }
                                            }
                                        }
                                        Err(error) => {
                                            let mut body = identity;
                                            body["error"] = json!(error);
                                            let _ = output.send(json!({"type":"music_beats_error","body":body})).await;
                                        }
                                    }
                                    jobs.lock().expect("beat jobs poisoned").remove(&request_id);
                                });
                                continue;
                            }
                            tokio::task::spawn_blocking(move || {
                                let _permit = permit;
                                let media = BeatRuntime::read_source(&path);
                                match media {
                                    Ok(bytes) => {
                                        let request_id_string = request_id.to_string();
                                        let job = MusicJob {
                                            request_id: &request_id_string,
                                            track_name: &track_name,
                                            audio_path: &audio_path,
                                            stream,
                                            min_confidence,
                                            backend,
                                            enabled: true,
                                        };
                                        let _ = runtime.runtime.run(&bytes, &job, &|| token.is_cancelled() || runtime.changed(&settings), |frame| {
                                            if output.blocking_send(frame).is_err() { token.cancel(); }
                                        });
                                    }
                                    Err(reason) => {
                                        let frame = json!({"type":"music_beats_error","body":{
                                            "track_name":track_name,"audio_path":audio_path,
                                            "request_id":request_id,"error":reason.to_string()
                                        }});
                                        let _ = output.blocking_send(frame);
                                    }
                                }
                                jobs.lock().expect("beat jobs poisoned").remove(&request_id);
                            });
                        }
                        GameCommand::CancelMusicBeats { request_id } => {
                            let token = beat_jobs.lock().expect("beat jobs poisoned").get(&request_id).cloned();
                            match token {
                                Some(token) => {
                                    token.cancel();
                                    tx.send(json!({"type":"music_beats_cancel_ack","command_id":id,"request_id":request_id})).await.map_err(io::Error::other)?;
                                }
                                None => tx.send(error(Some(id),"ownership_denied","unknown or completed beat job")).await.map_err(io::Error::other)?,
                            }
                        }
                        GameCommand::GetGameSettings {} => {
                            match api.settings.snapshot_all() {
                                Ok(snapshot) => tx.send(game_settings_frame(&snapshot, Some(id), "game_settings")).await.map_err(io::Error::other)?,
                                Err(reason) => tx.send(error(Some(id),"settings_unavailable",reason)).await.map_err(io::Error::other)?,
                            }
                        }
                        GameCommand::UpdateContext {context} => {
                            if let Err(reason) = sessions.can_record(session,config.max_requests_per_session) {
                                tx.send(error(Some(id),"capacity",reason)).await.map_err(io::Error::other)?;
                                continue;
                            }
                            let revision = context.revision;
                            match sessions.update_context(session,context) {
                                Err(reason)=>tx.send(error(Some(id),"context_rejected",reason)).await.map_err(io::Error::other)?,
                                Ok(())=> {
                                    let ack = json!({"type":"context_applied","command_id":id,"revision":revision});
                                    sessions.record(session,id,fingerprint,Receipt::Ack(ack.clone()),config.max_requests_per_session).map_err(io::Error::other)?;
                                    tx.send(ack).await.map_err(io::Error::other)?;
                                }
                            }
                        }
                        GameCommand::ReportPtt {capture_id,generation,active,cancelled} => {
                            if let Err(reason) = sessions.can_record(session,config.max_requests_per_session) {
                                tx.send(error(Some(id),"capacity",reason)).await.map_err(io::Error::other)?;
                                continue;
                            }
                            match sessions.report_ptt(session,PttReport {capture_id,generation,active,cancelled}) {
                                Err(reason)=>tx.send(error(Some(id),"ptt_rejected",reason)).await.map_err(io::Error::other)?,
                                Ok(())=> {
                                    let ack=json!({"type":"ptt_accepted","command_id":id,"capture_id":capture_id,"generation":generation});
                                    sessions.record(session,id,fingerprint,Receipt::Ack(ack.clone()),config.max_requests_per_session).map_err(io::Error::other)?;
                                    tx.send(ack).await.map_err(io::Error::other)?;
                                }
                            }
                        }
                        GameCommand::ReportPlayback {request_id,playback_id,phase} => {
                            if let Err(reason) = sessions.can_record(session,config.max_requests_per_session) {
                                tx.send(error(Some(id),"capacity",reason)).await.map_err(io::Error::other)?;
                                continue;
                            }
                            match sessions.request(session,request_id) {
                                None => tx.send(error(Some(id),"ownership_denied","unknown game request")).await.map_err(io::Error::other)?,
                                Some(handle) => {
                                    let snapshot=handle.snapshot();
                                    let audio_ready=matches!(&snapshot.state,RequestState::Finished(RequestOutcome::Success(response)) if response.audio.is_some());
                                    if !audio_ready { tx.send(error(Some(id),"audio_unavailable","request has no completed audio asset")).await.map_err(io::Error::other)?; continue; }
                                    match sessions.report_playback(session,request_id,PlaybackReport {playback_id,phase}) {
                                        Err(reason)=>tx.send(error(Some(id),"playback_rejected",reason)).await.map_err(io::Error::other)?,
                                        Ok(())=> {
                                            let ack=json!({"type":"playback_accepted","command_id":id,"request_id":request_id,"phase":phase});
                                            sessions.record(session,id,fingerprint,Receipt::Ack(ack.clone()),config.max_requests_per_session).map_err(io::Error::other)?;
                                            tx.send(ack).await.map_err(io::Error::other)?;
                                        }
                                    }
                                }
                            }
                        }
                        GameCommand::ReadAudioChunk {request_id,offset,length} => {
                            if length == 0 || length > 16_384 { tx.send(error(Some(id),"invalid_chunk","chunk length must be 1..16384")).await.map_err(io::Error::other)?; continue; }
                            let Some(handle)=sessions.request(session,request_id) else {
                                tx.send(error(Some(id),"ownership_denied","unknown game request")).await.map_err(io::Error::other)?; continue;
                            };
                            let snapshot=handle.snapshot();
                            let RequestState::Finished(RequestOutcome::Success(response))=&snapshot.state else {
                                tx.send(error(Some(id),"audio_unavailable","request is not completed")).await.map_err(io::Error::other)?; continue;
                            };
                            let Some(audio)=&response.audio else {
                                tx.send(error(Some(id),"audio_unavailable","request has no audio")).await.map_err(io::Error::other)?; continue;
                            };
                            if offset > audio.bytes.len() {tx.send(error(Some(id),"invalid_chunk","offset exceeds asset size")).await.map_err(io::Error::other)?; continue;}
                            let end=offset.saturating_add(length).min(audio.bytes.len());
                            tx.send(json!({"type":"audio_chunk","command_id":id,"request_id":request_id,"offset":offset,"next_offset":end,"size_bytes":audio.bytes.len(),"base64":STANDARD.encode(&audio.bytes[offset..end])})).await.map_err(io::Error::other)?;
                        }
                        _=>unreachable!(),
                    }
                }
            }
        }
        Ok::<(),io::Error>(())
    }.await;
    for token in beat_jobs.lock().expect("beat jobs poisoned").values() {
        token.cancel();
    }
    lease.clear();
    drop(tx);
    // Normal protocol closure drains queued terminal frames, but never waits
    // indefinitely for a non-reading peer or for detached producer clones.
    finish.cancel();
    if tokio::time::timeout(Duration::from_secs(2), &mut writer)
        .await
        .is_err()
    {
        connection_stop.cancel();
        let _ = writer.await;
    }
    result
}

async fn accept_request(
    result: Result<RequestHandle, crate::request::SubmitError>,
    session: Uuid,
    id: Uuid,
    fingerprint: Value,
    capacity: usize,
    sessions: &Arc<Sessions>,
    tx: &mpsc::Sender<Value>,
) -> io::Result<()> {
    let handle = match result {
        Ok(h) => h,
        Err(e) => {
            tx.send(error(Some(id), "request_rejected", e))
                .await
                .map_err(io::Error::other)?;
            return Ok(());
        }
    };
    if let Err(e) = sessions.record(
        session,
        id,
        fingerprint,
        Receipt::Request(handle.clone()),
        capacity,
    ) {
        handle.cancel();
        tx.send(error(Some(id), "capacity", e))
            .await
            .map_err(io::Error::other)?;
        return Ok(());
    }
    tx.send(json!({"type":"request_accepted","command_id":id,"request_id":handle.id().0,"replayed":false})).await.map_err(io::Error::other)?;
    let sessions = Arc::clone(sessions);
    tokio::spawn(async move {
        let mut observer = handle.observe();
        while let Ok(Some(snapshot)) = observer.next().await {
            sessions
                .push(session, request_frame(&snapshot, session))
                .await;
        }
    });
    Ok(())
}

async fn read_bounded_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    line: &mut Vec<u8>,
    limit: usize,
) -> io::Result<Option<String>> {
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if line.is_empty() {
                return Ok(None);
            }
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "incomplete command frame",
            ));
        }
        let count = available
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(available.len(), |i| i + 1);
        if line.len().saturating_add(count) > limit.saturating_add(1) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "command exceeds configured limit",
            ));
        }
        line.extend_from_slice(&available[..count]);
        reader.consume(count);
        if line.last() == Some(&b'\n') {
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            return String::from_utf8(std::mem::take(line))
                .map(Some)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e));
        }
    }
}

#[cfg(test)]
mod ownership_linearization_tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    #[tokio::test]
    async fn revoked_connection_interrupts_backpressured_writer() {
        let (writer, mut reader) = tokio::io::duplex(8);
        let (tx, rx) = mpsc::channel(2);
        let listener = CancellationToken::new();
        let connection = listener.child_token();
        let task = tokio::spawn(write_connection(
            writer,
            rx,
            connection.clone(),
            CancellationToken::new(),
            None,
        ));
        tx.send(json!({"payload": "x".repeat(4096)})).await.unwrap();
        let mut bytes = [0; 8];
        tokio::time::timeout(Duration::from_secs(2), reader.read_exact(&mut bytes))
            .await
            .unwrap()
            .unwrap();
        connection.cancel();
        tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(!listener.is_cancelled());
        assert!(tx.is_closed());
    }

    #[tokio::test]
    async fn terminal_frame_drains_even_with_other_producers_alive() {
        let (writer, mut reader) = tokio::io::duplex(1024);
        let (tx, rx) = mpsc::channel(2);
        let connection = CancellationToken::new();
        let finish = CancellationToken::new();
        let frame = json!({"type": "terminal"});
        tx.send(frame.clone()).await.unwrap();
        let task = tokio::spawn(write_connection(
            writer,
            rx,
            connection.clone(),
            finish.clone(),
            None,
        ));
        finish.cancel();
        tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await.unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(), frame);
        assert!(tx.is_closed());
        assert!(connection.is_cancelled());
    }

    #[tokio::test]
    async fn interrupted_read_preserves_partial_command() {
        let (mut writer, reader) = tokio::io::duplex(128);
        let mut reader = BufReader::new(reader);
        let mut line = Vec::new();
        writer.write_all(b"partial").await.unwrap();
        assert!(
            tokio::time::timeout(
                Duration::from_millis(20),
                read_bounded_line(&mut reader, &mut line, 64)
            )
            .await
            .is_err()
        );
        assert_eq!(line, b"partial");
        writer.write_all(b" command\nnext\n").await.unwrap();
        assert_eq!(
            read_bounded_line(&mut reader, &mut line, 64)
                .await
                .unwrap()
                .as_deref(),
            Some("partial command")
        );
        assert_eq!(
            read_bounded_line(&mut reader, &mut line, 64)
                .await
                .unwrap()
                .as_deref(),
            Some("next")
        );
    }

    #[tokio::test]
    async fn connection_observation_tracks_owner_transitions_not_stale_cleanup() {
        let sessions = Sessions::default();
        let mut updates = sessions.1.subscribe();
        let first = Uuid::new_v4();
        let next = Uuid::new_v4();
        let ttl = Duration::from_secs(60);
        let (old_tx, _old_rx) = mpsc::channel(4);
        let (id, token) = sessions
            .create(
                first,
                old_tx,
                CancellationToken::new(),
                2,
                ttl,
                SessionProtocol::GameLink,
            )
            .unwrap();
        assert!(updates.has_changed().unwrap());
        updates.borrow_and_update();
        let (new_tx, _new_rx) = mpsc::channel(4);
        sessions
            .resume(id, token, next, new_tx, CancellationToken::new(), ttl)
            .await
            .unwrap();
        assert!(!updates.has_changed().unwrap());
        sessions.clear(id, first);
        assert!(!updates.has_changed().unwrap());
        sessions.clear(id, next);
        assert!(updates.has_changed().unwrap());
        updates.borrow_and_update();
        let (reconnect_tx, _reconnect_rx) = mpsc::channel(4);
        sessions
            .resume(
                id,
                token,
                first,
                reconnect_tx,
                CancellationToken::new(),
                ttl,
            )
            .await
            .unwrap();
        assert!(updates.has_changed().unwrap());
        updates.borrow_and_update();
        sessions.disconnect_all();
        assert!(updates.has_changed().unwrap());
        updates.borrow_and_update();
        sessions.disconnect_all();
        assert!(!updates.has_changed().unwrap());
    }

    #[tokio::test]
    async fn resume_waits_for_an_admitted_command_before_transferring_ownership() {
        let sessions = Arc::new(Sessions::default());
        let first = Uuid::new_v4();
        let next = Uuid::new_v4();
        let (old_tx, _old_rx) = mpsc::channel(4);
        let (id, token) = sessions
            .create(
                first,
                old_tx,
                CancellationToken::new(),
                2,
                Duration::from_secs(60),
                SessionProtocol::GameLink,
            )
            .unwrap();
        let gate = sessions.command_gate(id).unwrap();
        let admitted = gate.lock().await;
        let (new_tx, _new_rx) = mpsc::channel(4);
        let copy = Arc::clone(&sessions);
        let mut handover = tokio::spawn(async move {
            copy.resume(
                id,
                token,
                next,
                new_tx,
                CancellationToken::new(),
                Duration::from_secs(60),
            )
            .await
        });
        assert!(
            tokio::time::timeout(Duration::from_millis(25), &mut handover)
                .await
                .is_err()
        );
        assert!(sessions.is_active(id, first));
        assert!(!sessions.is_active(id, next));
        drop(admitted);
        assert!(handover.await.unwrap().is_ok());
        assert!(!sessions.is_active(id, first));
        assert!(sessions.is_active(id, next));
    }
}
