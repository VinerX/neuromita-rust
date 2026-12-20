//! Unity transport ownership and task ownership are independent. A new game
//! can take input immediately, but only an exact retry can move a task to it.
use super::*;
use crate::{
    generation::GenerationRequest, presentation::speech_capture::SharedSpeechCapture,
    timeline::selection::TimelineTurn,
};
use std::{
    collections::HashMap,
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard, watch};
use tokio_util::sync::CancellationToken;

struct Peer {
    session: Uuid,
    connection: Uuid,
    output: mpsc::Sender<Value>,
    stop: CancellationToken,
    speech: SharedSpeechCapture,
    input: Option<(CancellationToken, watch::Sender<bool>)>,
}

impl Peer {
    fn activate(&mut self) {
        let stop = self.stop.child_token();
        let speaking = super::super::unity_speech::supervise_continuous(
            self.speech.clone(),
            self.output.clone(),
            stop.clone(),
            unity_id(self.session),
        );
        self.input = Some((stop, speaking));
    }

    fn deactivate(&mut self) {
        if let Some((stop, _)) = self.input.take() {
            stop.cancel();
        }
    }

    fn send(&self, frame: Value) {
        if self.output.try_send(frame).is_err() {
            self.stop.cancel();
        }
    }
}

struct Access {
    turn: TimelineTurn,
    exact: Option<HardcoreTurnScope>,
}

impl Access {
    fn capture(
        api: &GameLinkServices,
        character: CharacterId,
        exact: Option<HardcoreTurnScope>,
    ) -> Result<Self, String> {
        let settings = api
            .settings
            .snapshot_all()
            .map_err(|_| "settings unavailable")?;
        if settings.closed
            || !settings.values.game_link.enabled
            || settings.values.game_link.ignore_requests
        {
            return Err("Blocked by settings".into());
        }
        if api.desktop.owns(character) {
            return Err("character is on desktop".into());
        }
        let timeline = api.timeline.lock().map_err(|_| "timeline poisoned")?;
        let turn = timeline
            .assert_game_scope(character, exact.as_ref())
            .and_then(|_| timeline.assert_gameplay_ready())
            .and_then(|_| timeline.assert_selection(timeline.selection()))
            .and_then(|_| timeline.capture_turn(character, None, timeline.anchor()))
            .map_err(|error| error.to_string())?;
        Ok(Self { turn, exact })
    }

    fn current(&self, api: &GameLinkServices) -> bool {
        Self::capture(api, self.turn.character, self.exact.clone()).is_ok_and(|now| {
            now.turn.selection == self.turn.selection &&
            // The exact stamp above checks the instance epoch. The primary
            // template epoch is only authoritative for Sandbox requests.
            (self.exact.is_some() || (now.turn.owner == self.turn.owner &&
                now.turn.context_epoch == self.turn.context_epoch))
        })
    }
}

struct Entry {
    fingerprint: ring::digest::Digest,
    uid: Uuid,
    recipient: Uuid,
    access: Access,
    latest: Value,
    completed: Option<Instant>,
    revoked: bool,
}

impl Entry {
    fn available(&self, api: &GameLinkServices) -> bool {
        !self.revoked && self.access.current(api)
    }

    fn frame(&self, session: Uuid) -> Value {
        let mut frame = refresh_voice_path(self.latest.clone());
        if self.access.exact.is_none() {
            frame["body"]["data"]["client_id"] = json!(unity_id(session));
            frame["body"]["data"]["client_role"] = json!("game");
        }
        frame
    }
}

#[derive(Default)]
struct State {
    games: Vec<Peer>,
    requests: HashMap<Uuid, Entry>,
    uids: HashMap<Uuid, Uuid>,
}

impl State {
    fn owner(&self, connection: Uuid) -> Option<&Peer> {
        self.games
            .last()
            .filter(|p| p.connection == connection && !p.stop.is_cancelled())
    }

    fn lookup(&self, connection: Uuid, uid: Uuid, api: &GameLinkServices) -> Option<&Entry> {
        let peer = self.owner(connection)?;
        let task = self.requests.get(self.uids.get(&uid)?)?;
        (task.recipient == peer.session && task.available(api)).then_some(task)
    }

    fn expire(&mut self, config: &GameLinkConfig) {
        self.requests.retain(|_, entry| {
            if entry
                .completed
                .is_some_and(|at| at.elapsed() >= config.disconnected_session_ttl)
                && !self
                    .games
                    .iter()
                    .any(|peer| peer.session == entry.recipient)
            {
                self.uids.remove(&entry.uid);
                return false;
            }
            true
        });
    }
}

#[derive(Default)]
pub(in crate::game_link) struct Hub {
    state: Mutex<State>,
    observation: Arc<AsyncMutex<()>>,
    shutdown: CancellationToken,
}

impl Hub {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().expect("Unity delivery registry poisoned")
    }

    pub(super) fn connect(
        &self,
        lease: &ConnectionLease,
        session: Uuid,
        output: &mpsc::Sender<Value>,
        api: &GameLinkServices,
    ) {
        let mut state = self.state();
        if let Some(peer) = state.games.last_mut() {
            peer.deactivate();
        }
        let mut peer = Peer {
            session,
            connection: lease.connection,
            output: output.clone(),
            stop: lease.stop.clone(),
            speech: api.speech_capture.clone(),
            input: None,
        };
        peer.activate();
        state.games.push(peer);
    }

    pub(in crate::game_link) fn disconnect(&self, connection: Uuid) {
        let mut state = self.state();
        let Some(index) = state.games.iter().position(|p| p.connection == connection) else {
            return;
        };
        state.games.remove(index).deactivate();
        if index == state.games.len()
            && let Some(previous) = state.games.last_mut()
        {
            previous.activate();
        }
    }

    pub(in crate::game_link) fn disconnect_all(&self) {
        let mut state = self.state();
        for mut peer in state.games.drain(..) {
            peer.deactivate();
        }
    }

    pub(in crate::game_link) fn revoke_tasks(&self) {
        for entry in self.state().requests.values_mut() {
            entry.revoked = true;
        }
    }

    pub(super) fn owns(&self, connection: Uuid) -> bool {
        self.state().owner(connection).is_some()
    }

    pub(super) fn input(&self, connection: Uuid) -> Option<CancellationToken> {
        Some(self.state().owner(connection)?.input.as_ref()?.0.clone())
    }

    pub(super) fn speaking(&self, connection: Uuid, active: bool) -> bool {
        let state = self.state();
        let Some((_, sender)) = state.owner(connection).and_then(|peer| peer.input.as_ref()) else {
            return false;
        };
        sender.send_replace(active);
        true
    }

    pub(super) fn write(
        &self,
        connection: Uuid,
        apply: impl FnOnce() -> Result<Value, TimelineError>,
    ) -> Result<Value, TimelineError> {
        let state = self.state();
        state.owner(connection).ok_or(TimelineError::Invalid(
            "Only the current game input owner can modify Unity sessions",
        ))?;
        apply()
    }

    pub(super) fn receipt(
        &self,
        connection: Uuid,
        api: &GameLinkServices,
        character: CharacterId,
        data: ActionReceiptData,
    ) -> Result<Value, TimelineError> {
        let state = self.state();
        state
            .lookup(connection, data.turn_uid, api)
            .filter(|entry| {
                entry.access.turn.character == character
                    && entry.access.exact.is_none()
                    && matches!(
                        entry.latest["status"].as_str(),
                        Some("SUCCESS" | "FAILED_ON_VOICEOVER")
                    )
            })
            .ok_or(TimelineError::Invalid("Action receipt is unavailable"))?;
        record_action_receipts(api, character, data)
    }

    pub(super) fn status(&self, connection: Uuid, uid: Uuid, api: &GameLinkServices) -> Value {
        let state = self.state();
        let Some(entry) = state.lookup(connection, uid, api) else {
            return unavailable();
        };
        // Python polls return the task dictionary, pushes wrap it in task_update.
        let mut frame = entry.frame(entry.recipient);
        let mut body = frame["body"].take();
        if entry.access.exact.is_none()
            && let Some(path) = body["result"]["voiceover_path"].as_str()
        {
            body["result"]["audio_path"] = json!(path);
        }
        body
    }

    pub(super) fn admit(
        self: &Arc<Self>,
        lease: &ConnectionLease,
        api: &Arc<GameLinkServices>,
        config: &GameLinkConfig,
        task: Task,
        mut wire: Value,
        route: &mut TaskRoute,
    ) -> Result<(), String> {
        let mut state = self.state();
        let session = state
            .owner(lease.connection)
            .ok_or("Only the current game input owner can create tasks")?
            .session;
        let fields = wire.as_object_mut().ok_or("invalid Unity request")?;
        fields.remove("session_id");
        fields.remove("client_role");
        wire.sort_all_objects();
        let fingerprint = ring::digest::digest(
            &ring::digest::SHA256,
            &serde_json::to_vec(&wire).map_err(|e| e.to_string())?,
        );
        state.expire(config);
        let id = task.req_id;
        if let Some(entry) = state.requests.get_mut(&id) {
            if entry.fingerprint.as_ref() != fingerprint.as_ref() {
                return Err("Game request ID reused with different content".into());
            }
            if !entry.available(api) {
                return Err("Game request is no longer available".into());
            }
            entry.recipient = session;
            let frame = entry.frame(session);
            state
                .owner(lease.connection)
                .ok_or("game disconnected")?
                .send(frame);
            return Ok(());
        }
        if state.uids.contains_key(&id) {
            return Err("task UID is already in use".into());
        }
        if state.requests.len() >= config.max_requests_per_session {
            return Err("game request capacity reached".into());
        }
        let scope = task.exact_scope()?;
        let access = Access::capture(api, task.character, scope.clone())?;
        if scope.is_some() {
            route.data["hardcore_actor_memory"] = task.context["hardcore_actor_memory"].clone();
        }
        let durable = scope.is_none() && task.is_player_reply();
        let job = match task.kind.as_str() {
            "system_info_flush" | "game_master_observe" => {
                service::prepare(api, session, access.turn, &task, &self.observation)?
            }
            _ if task.character == CharacterId::GameMaster => {
                return Err("invalid service task identity".into());
            }
            _ if durable => match recover_player_task(api, &task, &wire, route)? {
                PlayerRecovery::Terminal(frame) => Job::Recovered(frame),
                PlayerRecovery::Running(handle) => Job::Request(handle),
                PlayerRecovery::Submit { input_exists } => Job::Request(task.submit(
                    api,
                    session,
                    scope,
                    Some((RequestId(id), input_exists)),
                )?),
            },
            _ => Job::Request(task.submit(api, session, scope, None)?),
        };
        let uid = match &job {
            Job::Request(handle) => handle.id().0,
            Job::Observe(..) => Uuid::new_v4(),
            Job::Recovered(_) => id,
        };
        let (latest, completed) = match &job {
            Job::Recovered(frame) => (frame.clone(), Some(Instant::now())),
            _ => (route.frame(uid, 0, "PENDING", json!({}), None), None),
        };
        let entry = Entry {
            fingerprint,
            uid,
            recipient: session,
            access,
            latest,
            completed,
            revoked: false,
        };
        let frame = entry.frame(session);
        state.uids.insert(uid, id);
        state.requests.insert(id, entry);
        if let Some(peer) = state.owner(lease.connection) {
            peer.send(frame);
        }
        if completed.is_none() {
            tokio::spawn(
                self.clone()
                    .follow(api.clone(), job, route.clone(), id, uid, durable),
            );
        }
        Ok(())
    }

    async fn follow(
        self: Arc<Self>,
        api: Arc<GameLinkServices>,
        job: Job,
        route: TaskRoute,
        id: Uuid,
        uid: Uuid,
        durable: bool,
    ) {
        let frame = tokio::select! {
            biased;
            _ = self.shutdown.cancelled() => return,
            result = async {
                match job {
                    Job::Request(handle) => match handle.wait().await {
                        Ok(snapshot) => route.update(&snapshot),
                        Err(_) => route.frame(uid, 1, "CANCELLED", json!({}), Some("Task is unavailable")),
                    },
                    Job::Observe(request, _permit) => {
                        if !self.state().requests.get(&id).is_some_and(|e| e.available(&api)) {
                            return route.frame(uid,1,"ABORTED",json!({}),Some("GameMaster observation expired"));
                        }
                        match api.generator.generate(*request).await {
                            Ok(proposal) => route.frame(uid, 1, "SUCCESS", service::control_reply(&proposal), None),
                            Err(_) => route.frame(uid, 1, "FAILED_ON_GENERATION",json!({}),Some("GameMaster observation failed")),
                        }
                    }
                    Job::Recovered(_) => unreachable!(),
                }
            } => result,
        };
        let mut state = self.state();
        let Some(entry) = state.requests.get_mut(&id) else {
            return;
        };
        let frame = if entry.available(&api) {
            frame
        } else {
            entry.revoked = true;
            route.frame(
                uid,
                1,
                if entry.access.exact.is_some() {
                    "CANCELLED"
                } else {
                    "ABORTED"
                },
                json!({}),
                Some("Task is unavailable"),
            )
        };
        if durable && let Err(error) = finish_player_task(&api.timeline, RequestId(id), &frame) {
            tracing::warn!(%id, %error, "Unity delivery receipt could not be persisted");
        }
        entry.completed = Some(Instant::now());
        entry.latest = frame;
        let session = entry.recipient;
        let frame = entry.frame(session);
        if let Some(peer) = state
            .games
            .last()
            .filter(|peer| peer.session == session && !peer.stop.is_cancelled())
        {
            peer.send(frame);
        }
    }

    pub(in crate::game_link) fn shutdown(&self) {
        self.shutdown.cancel();
        self.disconnect_all();
    }
}

pub(super) enum Job {
    Request(RequestHandle),
    Observe(Box<GenerationRequest>, OwnedMutexGuard<()>),
    Recovered(Value),
}

fn unavailable() -> Value {
    error(None, "task_unavailable", "Task is unavailable")
}

#[derive(Clone)]
pub(in crate::game_link) struct OutputGuard {
    connection: Uuid,
    enabled: Arc<AtomicBool>,
    hub: Arc<Hub>,
    api: Arc<GameLinkServices>,
}

impl OutputGuard {
    pub(in crate::game_link) fn new(
        connection: Uuid,
        hub: &Arc<Hub>,
        api: &Arc<GameLinkServices>,
    ) -> Self {
        Self {
            connection,
            enabled: Arc::default(),
            hub: hub.clone(),
            api: api.clone(),
        }
    }

    pub(in crate::game_link) fn enable(&self) {
        self.enabled.store(true, Ordering::Release);
    }

    /// Recheck after queueing: a handoff, death or branch selection may have
    /// occurred while a previous frame was being written to a slow client.
    pub(in crate::game_link) fn validate(&self, mut frame: Value) -> Option<Value> {
        if !self.enabled.load(Ordering::Acquire) {
            return Some(frame);
        }
        let kind = frame["type"].as_str()?;
        let push = kind == "task_update";
        if push && frame["status"] == "ABORTED" && frame["body"]["result"] == json!({}) {
            return Some(frame);
        }
        if push || matches!(kind, "chat" | "react" | "idle") {
            let uid = Uuid::parse_str(frame["uid"].as_str()?).ok()?;
            let state = self.hub.state();
            if state.lookup(self.connection, uid, &self.api).is_none() {
                if !push {
                    return Some(unavailable());
                }
                let peer = state.owner(self.connection)?;
                let entry = state.requests.get(state.uids.get(&uid)?)?;
                if entry.recipient != peer.session {
                    return None;
                }
                frame["status"] = json!("CANCELLED");
                frame["body"]["status"] = json!("CANCELLED");
                frame["body"]["result"] = json!({});
                frame["body"]["error"] = json!("Task is unavailable");
            }
        } else if (kind.starts_with("asr_") || kind.starts_with("music_beats_"))
            && !self.hub.owns(self.connection)
            && kind != "music_beats_error"
        {
            return None;
        }
        Some(frame)
    }
}
