//! Unity transport ownership and task ownership are independent. A new game
//! can take input immediately, but only an exact retry can move a task to it.
use super::*;
use crate::game_link::UnityRetry;
use crate::{
    presentation::speech_capture::SharedSpeechCapture, request::unity_service::Observation,
    timeline::selection::TimelineTurn,
};
use std::{
    collections::HashMap,
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard, watch};
use tokio_util::sync::CancellationToken;

#[path = "retry.rs"]
mod retry;

struct Peer {
    api: std::sync::Weak<GameLinkServices>,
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
    game_master_enabled: bool,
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
            || (character == CharacterId::GameMaster
                && !settings.values.dialogue.game_master_enabled)
        {
            return Err("Blocked by settings".into());
        }
        if api.desktop.owns(character) {
            return Err("character is on desktop".into());
        }
        let timeline = api.timeline.lock().map_err(|_| "timeline poisoned")?;
        let instance = timeline
            .for_game_scope(character, exact.as_ref())
            .map_err(|e| e.to_string())?;
        let timeline = instance.as_ref().map_or(&*timeline, |(_, scoped)| scoped);
        let turn = timeline
            .assert_gameplay_ready()
            .and_then(|_| timeline.assert_selection(timeline.selection()))
            .and_then(|_| timeline.capture_turn(character, None, timeline.anchor()))
            .map_err(|error| error.to_string())?;
        Ok(Self {
            turn,
            exact,
            game_master_enabled: settings.values.dialogue.game_master_enabled,
        })
    }

    fn current(&self, api: &GameLinkServices) -> bool {
        Self::capture(api, self.turn.character, self.exact.clone()).is_ok_and(|now| {
            now.turn.selection == self.turn.selection
                && now.turn.owner == self.turn.owner
                && now.turn.context_epoch == self.turn.context_epoch
        })
    }
}

pub(super) enum Submission {
    Actor(Task),
    Cartridge(cartridge_runtime::Turn),
}

fn retry_message_id(request: &str) -> String {
    format!("in:{}", request.trim())
}

// Only sandbox_input can promote a validated private event to a durable React turn.
// Unity needs the same transport key from the first PENDING through every attempt.
fn mark_private_reaction(data: &mut Value, input: Option<TurnIntent>) {
    if let Some(TurnIntent::React(_)) = input
        && let Some(request) = data["req_id"].as_str()
    {
        data["unity_retry_message_id"] = json!(retry_message_id(request));
    }
}

enum Authority {
    Actor(Access),
    Cartridge(cartridge_link::Scope),
}

impl Authority {
    fn current(&self, api: &GameLinkServices) -> bool {
        match self {
            Self::Actor(access) => access.current(api),
            Self::Cartridge(scope) => scope.current(api),
        }
    }

    fn exact(&self) -> bool {
        matches!(self, Self::Actor(access) if access.exact.is_some())
    }
}

struct Entry {
    receipt: cartridge_runtime::Receipt,
    uid: Uuid,
    recipient: Uuid,
    access: Authority,
    latest: Value,
    completed: Option<Instant>,
    revoked: bool,
}

impl Entry {
    fn available(&self, api: &GameLinkServices) -> bool {
        !self.revoked && self.receipt.current() && self.access.current(api)
    }

    fn frame(&self, session: Uuid) -> Value {
        let mut frame = refresh_voice_path(self.latest.clone());
        if !self.access.exact() {
            frame["body"]["data"]["client_id"] = json!(unity_id(session));
            frame["body"]["data"]["client_role"] = json!("game");
        }
        frame
    }
}

#[derive(Default)]
struct State {
    // Virtual jobs have no RequestHandle. Their lifetime spans reconnects until explicit revocation.
    virtual_generation: CancellationToken,
    // Only the current failed attempt owns the captured game context.
    retry: Option<retry::Failure>,
    hardcore: Option<retry::ExactAttempt>,
    games: Vec<Peer>,
    cartridges: cartridge_link::Cartridges,
    cartridge_attempt: Option<(Uuid, cartridge_runtime::Turn)>,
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
        let now = Instant::now();
        self.requests.retain(|_, entry| {
            let disconnected = !self
                .games
                .iter()
                .any(|peer| peer.session == entry.recipient);
            if entry.receipt.expired(
                now,
                entry.completed,
                disconnected,
                config.disconnected_session_ttl,
            ) {
                self.uids.remove(&entry.uid);
                return false;
            }
            true
        });
    }
}

#[derive(Default)]
pub(in crate::game_link) struct Hub {
    retry_available: watch::Sender<Option<UnityRetry>>,
    state: Mutex<State>,
    observation: Arc<AsyncMutex<()>>,
    shutdown: CancellationToken,
}

struct DeliveryAttempt {
    virtual_generation: CancellationToken,
    id: Uuid,
    uid: Uuid,
    durable: bool,
    connection: Uuid,
}

impl Hub {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().expect("Unity delivery registry poisoned")
    }

    pub(in crate::game_link) fn owns_failed_request(
        &self,
        session: Uuid,
        request: RequestId,
        turn: TimelineTurn,
        hardcore: Option<(&str, u64)>,
    ) -> bool {
        let state = self.state();
        let Some(peer) = state.games.last().filter(|p| p.session == session) else {
            return false;
        };
        let Some(api) = peer.api.upgrade() else {
            return false;
        };
        let Some(entry) = state.lookup(peer.connection, request.0, &api) else {
            return false;
        };
        let Authority::Actor(access) = &entry.access else {
            return false;
        };
        entry.uid == request.0
            && entry.completed.is_some()
            && access.turn.character == turn.character
            && access.turn.owner == turn.owner
            && access.turn.selection == turn.selection
            && access.turn.context_epoch == turn.context_epoch
            && access
                .exact
                .as_ref()
                .map(|scope| (scope.actor_instance_id.as_str(), scope.epoch))
                == hardcore
    }

    pub(in crate::game_link) fn cancel_request(
        &self,
        session: Uuid,
        request: RequestId,
    ) -> Result<crate::request::CancelResult, String> {
        // Keep ownership stable through cancellation, including reconnects and retries.
        let state = self.state();
        let peer = state
            .games
            .last()
            .filter(|p| p.session == session)
            .ok_or("Unity session is no longer active")?;
        let api = peer.api.upgrade().ok_or("GameLink stopped")?;
        let entry = state
            .lookup(peer.connection, request.0, &api)
            .filter(|e| e.uid == request.0 && e.completed.is_none())
            .ok_or("Unity turn expired")?;
        let Authority::Actor(access) = &entry.access else {
            return Err("Not a Unity actor turn".into());
        };
        let handle = api
            .chat
            .active_request(request)
            .map_err(|e| e.to_string())?
            .ok_or("Unity request is no longer active")?;
        let snapshot = handle.snapshot();
        if snapshot.metadata.source != RequestSource::Game(session)
            || snapshot.metadata.character_id != access.turn.character
            || snapshot.cancel_reason.is_some()
            || !snapshot.can_cancel()
        {
            return Err("Unity request is no longer cancellable".into());
        }
        Ok(handle.cancel())
    }

    pub(super) fn connect(
        &self,
        lease: &ConnectionLease,
        session: Uuid,
        output: &mpsc::Sender<Value>,
        api: &Arc<GameLinkServices>,
    ) {
        let mut state = self.state();
        if let Some(peer) = state.games.last_mut() {
            peer.deactivate();
        }
        state.hardcore = None;
        let mut peer = Peer {
            api: Arc::downgrade(api),
            session,
            connection: lease.connection,
            output: output.clone(),
            stop: lease.stop.clone(),
            speech: api.speech_capture.clone(),
            input: None,
        };
        peer.activate();
        state.games.push(peer);
        self.retry_available.send_replace(None);
    }

    pub(in crate::game_link) fn disconnect(&self, connection: Uuid) {
        let mut state = self.state();
        let Some(index) = state.games.iter().position(|p| p.connection == connection) else {
            return;
        };
        if index + 1 == state.games.len() {
            state.hardcore = None;
            self.retry_available.send_replace(None);
        }
        state.games.remove(index).deactivate();
        if index == state.games.len()
            && let Some(previous) = state.games.last_mut()
        {
            previous.activate();
        }
    }

    pub(in crate::game_link) fn disconnect_all(&self) {
        let mut state = self.state();
        self.clear_retry(&mut state);
        for mut peer in state.games.drain(..) {
            peer.deactivate();
        }
    }

    pub(in crate::game_link) fn revoke_tasks(&self) {
        let mut state = self.state();
        std::mem::take(&mut state.virtual_generation).cancel();
        self.clear_retry(&mut state);
        state.hardcore = None;
        for entry in state.requests.values_mut() {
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
        let mut state = self.state();
        let peer = state.owner(connection).ok_or(TimelineError::Invalid(
            "Only the current game input owner can modify Unity sessions",
        ))?;
        let result = apply()?;
        if let Some(failure) = &state.retry
            && peer
                .api
                .upgrade()
                .is_none_or(|api| !failure.current(&state, &api))
        {
            self.clear_retry(&mut state);
        }
        Ok(result)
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
                matches!(&entry.access, Authority::Actor(access)
                    if access.turn.character == character && access.exact.is_none())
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
        if !entry.access.exact()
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
        task: Submission,
        mut wire: Value,
        route: &mut TaskRoute,
    ) -> Result<(), String> {
        let mut state = self.state();
        let session = state
            .owner(lease.connection)
            .ok_or("Only the current game input owner can create tasks")?
            .session;
        let mut receipt = cartridge_runtime::Receipt::capture(&mut wire)?;
        state.expire(config);
        if state
            .retry
            .as_ref()
            .is_some_and(|failure| !state.uids.contains_key(&failure.uid))
        {
            self.clear_retry(&mut state);
        }
        let id = match &task {
            Submission::Actor(task) => task.req_id,
            Submission::Cartridge(turn) => request_identity(&turn.request),
        };
        if let Some(entry) = state.requests.get_mut(&id) {
            entry.receipt.check_retry(&receipt)?;
            if !entry.available(api) {
                return Err("Game request is no longer available".into());
            }
            entry.recipient = session;
            let uid = entry.uid;
            let frame = entry.frame(session);
            self.confirm_retry(&state, api, session, uid);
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
        // Unity promotes the pending context on the first frame. A retry key
        // on a Hardcore frame would cause Unity to reject the whole turn.
        let retry_key = match &task {
            Submission::Actor(t) if t.kind == "answer" && t.is_player_reply() => {
                route.data["req_id"].as_str()
            }
            Submission::Cartridge(t) if t.player_insertion().is_some() => Some(t.request.as_str()),
            _ => None,
        }
        .map(retry_message_id);
        let (access, job, durable) = match task {
            Submission::Actor(task) => self.prepare_actor(api, session, task, &wire, route)?,
            Submission::Cartridge(turn) => {
                let retained = turn.player_insertion().map(|_| turn.clone());
                let (scope, generation) =
                    state.cartridges.prepare(api, turn, &mut receipt, None)?;
                state.cartridge_attempt = retained.map(|turn| (id, turn));
                (
                    Authority::Cartridge(scope),
                    Job::Cartridge(Box::new(generation)),
                    false,
                )
            }
        };
        if !access.exact()
            && let Some(key) = retry_key
        {
            route.data["unity_retry_message_id"] = json!(key);
        }
        let uid = match &job {
            Job::Request(handle) => handle.id().0,
            Job::Observe(..) | Job::Cartridge(_) => Uuid::new_v4(),
            Job::Recovered(frame) => {
                let restored = frame["uid"]
                    .as_str()
                    .and_then(|s| Uuid::parse_str(s).ok())
                    .ok_or("Invalid stored Unity task identity")?;
                if state.uids.contains_key(&restored) || state.requests.contains_key(&restored) {
                    return Err("Stored Unity task UID is already in use".into());
                }
                restored
            }
        };
        let (latest, completed) = match &job {
            Job::Recovered(frame) => {
                // Startup recovery only knows the internal UUID. The verified
                // resubmission supplies the original (possibly opaque) wire ID.
                let mut frame = frame.clone();
                frame["body"]["type"] = json!(route.kind);
                let data = &mut frame["body"]["data"];
                for field in ["req_id", "event_type", "unity_retry_message_id"] {
                    if let Some(value) = route.data.get(field) {
                        data[field] = value.clone();
                    }
                }
                (frame, Some(Instant::now()))
            }
            _ => (route.frame(uid, 0, "PENDING", json!({}), None), None),
        };
        let entry = Entry {
            receipt,
            uid,
            recipient: session,
            access,
            latest,
            completed,
            revoked: false,
        };
        let frame = entry.frame(session);
        if durable {
            self.clear_retry(&mut state);
        }
        state.hardcore = entry
            .access
            .exact()
            .then_some(retry::ExactAttempt::Running(uid));
        state.uids.insert(uid, id);
        state.requests.insert(id, entry);
        if let Some(peer) = state.owner(lease.connection) {
            peer.send(frame);
        }
        if completed.is_none() {
            tokio::spawn(self.clone().follow(
                api.clone(),
                job,
                route.clone(),
                DeliveryAttempt {
                    virtual_generation: state.virtual_generation.clone(),
                    id,
                    uid,
                    durable,
                    connection: lease.connection,
                },
            ));
        }
        Ok(())
    }

    fn prepare_actor(
        &self,
        api: &GameLinkServices,
        session: Uuid,
        mut task: Task,
        wire: &Value,
        route: &mut TaskRoute,
    ) -> Result<(Authority, Job, bool), String> {
        let id = task.req_id;
        let scope = task.exact_scope()?;
        let access = Access::capture(api, task.character, scope.clone())?;
        if scope.is_none() {
            task.extract_directives(access.game_master_enabled);
        }
        if scope.is_some() {
            route.data["hardcore_actor_memory"] = task.context["hardcore_actor_memory"].clone();
        }
        let stats = if scope.is_none() && task.character != CharacterId::GameMaster {
            let timeline = api.timeline.lock().map_err(|_| "timeline poisoned")?;
            timeline
                .assert_turn(access.turn)
                .map_err(|e| e.to_string())?;
            let at = crate::timeline::ContextAnchor {
                branch_id: access.turn.selection.branch_id.0,
                through: access.turn.context_head,
            };
            let view = timeline.inspect_conversation_at(task.character, at)?;
            Some(character_stats(&view.state))
        } else {
            None
        };
        let input = if scope.is_none() {
            task.sandbox_input()?
        } else {
            None
        };
        let job = match (task.kind.as_str(), input) {
            ("system_info_flush" | "game_master_observe", _) => {
                service::prepare(api, session, access.turn, &task, &self.observation)?
            }
            _ if task.character == CharacterId::GameMaster => {
                return Err("invalid service task identity".into());
            }
            (_, Some(intent)) => match recover_player_task(api, &task, wire, route, intent)? {
                PlayerRecovery::Terminal(frame) => Job::Recovered(frame),
                PlayerRecovery::Running(handle) => Job::Request(handle),
                PlayerRecovery::Submit { input_exists } => Job::Request(task.submit(
                    api,
                    session,
                    scope,
                    Some((RequestId(id), input_exists)),
                    route,
                )?),
            },
            _ => Job::Request(task.submit(api, session, scope, None, route)?),
        };
        if let Some(stats) = stats {
            route.data["character_stats"] = stats;
        }
        mark_private_reaction(&mut route.data, input);
        Ok((Authority::Actor(access), job, input.is_some()))
    }

    fn publish_opener(
        &self,
        api: &GameLinkServices,
        connection: Uuid,
        uid: Uuid,
        frame: Value,
    ) -> bool {
        let state = self.state();
        let Some(entry) = state.lookup(connection, uid, api) else {
            return false;
        };
        if entry.completed.is_some() || entry.access.exact() {
            return false;
        }
        let Some(peer) = state.owner(connection) else {
            return false;
        };
        peer.send(frame);
        !peer.stop.is_cancelled()
    }

    async fn send_opener(
        &self,
        api: &GameLinkServices,
        connection: Uuid,
        handle: &RequestHandle,
        opener: crate::request::ToolOpener,
    ) {
        let uid = handle.id().0;
        let mut frame = json!({
            "type": "dialogue_interim", "uid": uid, "opener_id": format!("{uid}:{}", opener.depth),
            "phase": "pending", "text": opener.text,
        });
        if !self.publish_opener(api, connection, uid, frame.clone()) {
            return;
        }
        let mut staged = None;
        if let Some(speech) = opener.speech {
            // The final answer owns the voice worker once its text is ready.
            let mut updates = handle.observe();
            let end = async {
                while let Ok(Some(snapshot)) = updates.next().await {
                    if !matches!(
                        snapshot.state,
                        RequestState::Processing(crate::request::ProcessingStage::GeneratingText)
                    ) {
                        break;
                    }
                }
            };
            let audio = tokio::select! {
                biased;
                _ = end => None,
                result = async {
                    tokio_util::task::AbortOnDropHandle::new(tokio::spawn(speech)).await.ok()?.ok()
                } => result,
            };
            if let Some(audio) = audio {
                staged = VoiceFile::stage(audio).await.ok();
            }
        }
        if handle.snapshot().cancel_reason.is_some() {
            return;
        }
        frame["phase"] = json!("ready");
        frame["voiceover_path"] = json!(
            staged
                .as_ref()
                .map_or(std::path::Path::new(""), VoiceFile::path)
        );
        if self.publish_opener(api, connection, uid, frame)
            && let Some(file) = staged
        {
            file.publish();
        }
    }

    fn publish_voice_progress(&self, api: &GameLinkServices, id: Uuid, uid: Uuid, frame: Value) {
        let mut state = self.state();
        let Some(entry) = state.requests.get_mut(&id) else {
            return;
        };
        if entry.uid != uid
            || entry.completed.is_some()
            || entry.latest["status"] != "PENDING"
            || !entry.available(api)
        {
            return;
        }
        entry.latest = frame;
        let session = entry.recipient;
        let update = entry.frame(session);
        if let Some(peer) = state.games.last()
            && peer.session == session
            && !peer.stop.is_cancelled()
        {
            peer.send(update);
        }
    }

    async fn follow(
        self: Arc<Self>,
        api: Arc<GameLinkServices>,
        job: Job,
        route: TaskRoute,
        attempt: DeliveryAttempt,
    ) {
        let DeliveryAttempt {
            virtual_generation,
            id,
            uid,
            durable,
            connection,
        } = attempt;
        let mut generation_failed = false;
        let is_virtual = matches!(&job, Job::Cartridge(_) | Job::Observe(..));
        let outcome = tokio::select! {
            biased;
            _ = self.shutdown.cancelled() => return,
            _ = virtual_generation.cancelled(), if is_virtual => {
                Completion::Frame(route.frame(uid, 1, "CANCELLED", json!({}), Some("Task revoked")))
            }
            result = async {
                let frame = match job {
                    Job::Cartridge(generation) => {
                        let current = || self.state().requests.get(&id).is_some_and(|entry| entry.available(&api));
                        return Completion::Cartridge(generation.run(&api, current).await);
                    }
                    Job::Request(handle) => {
                        let mut observer = handle.observe();
                        loop {
                            let Ok(Some(snapshot)) = observer.next().await else {
                                break route.frame(uid, 1, "CANCELLED", json!({}), Some("Task is unavailable"));
                            };
                            for opener in handle.record.take_tool_openers() {
                                self.send_opener(&api, connection, &handle, opener).await;
                            }
                            if snapshot.is_resolved() {
                                generation_failed = matches!(snapshot.state,
                                    RequestState::Finished(RequestOutcome::TextGenerationFailed(_)));
                                let (frame, audio) = route.update(&snapshot).await;
                                return Completion::Reply(frame, audio);
                            }
                            if matches!(snapshot.state, RequestState::Processing(
                                crate::request::ProcessingStage::GeneratingVoice { .. }
                            )) {
                                let (frame, _) = route.update(&snapshot).await;
                                self.publish_voice_progress(&api, id, uid, frame);
                            }
                        }
                    }
                    Job::Observe(request, _permit) => {
                        if !self.state().requests.get(&id).is_some_and(|e| e.available(&api)) {
                            return Completion::Frame(route.frame(uid,1,"ABORTED",json!({}),Some("GameMaster observation expired")));
                        }
                        match request.generate(&api.generator).await {
                            Ok(proposal) => route.frame(uid, 1, "SUCCESS", service::control_reply(proposal), None),
                            Err(_) => route.frame(uid, 1, "FAILED_ON_GENERATION",json!({}),Some("GameMaster observation failed")),
                        }
                    }
                    Job::Recovered(_) => unreachable!(),
                };
                Completion::Frame(frame)
            } => result,
        };
        let mut state = self.state();
        let Some(entry) = state.requests.get_mut(&id).filter(|entry| entry.uid == uid) else {
            return;
        };
        let mut frame = if entry.available(&api) {
            outcome.publish(&api, &entry.access, &route, uid)
        } else {
            entry.revoked = true;
            route.frame(
                uid,
                1,
                if entry.access.exact() || matches!(&entry.access, Authority::Cartridge(_)) {
                    "CANCELLED"
                } else {
                    "ABORTED"
                },
                json!({}),
                Some("Task is unavailable"),
            )
        };
        if state
            .cartridge_attempt
            .as_ref()
            .is_some_and(|(key, _)| *key == id)
        {
            if frame["status"] == "FAILED_ON_GENERATION" {
                frame["body"]["data"]["cartridge_retry_available"] = json!(true);
            } else {
                state.cartridge_attempt = None;
            }
        }
        if matches!(state.hardcore, Some(retry::ExactAttempt::Running(active)) if active == uid) {
            state.hardcore = state.requests.get(&id).and_then(|entry| {
                let Authority::Actor(access) = &entry.access else {
                    return None;
                };
                if !generation_failed
                    || entry.revoked
                    || route.hardcore.is_none()
                    || frame["status"] != "FAILED_ON_GENERATION"
                    || state.owner(connection).is_none()
                {
                    return None;
                }
                let current =
                    Access::capture(&api, access.turn.character, access.exact.clone()).ok()?;
                frame["body"]["result"]["hardcore_retry_available"] = json!(true);
                Some(retry::ExactAttempt::Failed {
                    uid,
                    turn: current.turn,
                    route: Box::new(route.clone()),
                })
            });
        }
        let entry = state.requests.get_mut(&id).expect("locked Unity entry");
        let retry = if generation_failed
            && !entry.revoked
            && let Some((_, command)) = &route.retry
            && let Authority::Actor(access) = &entry.access
            && let Ok(timeline) = api.timeline.lock()
            && let Ok(at) =
                timeline.unity_retry_anchor(access.turn.character, RequestId(id), command.intent())
        {
            Some(retry::Failure {
                at,
                route,
                uid,
                restored_character: None,
            })
        } else {
            None
        };
        if durable {
            let mut stored = frame.clone();
            if let Some(failure) = &retry
                && let Authority::Actor(access) = &entry.access
            {
                stored["_retry_checkpoint"] = failure.checkpoint(access.turn);
            }
            if let Err(error) = finish_player_task(&api.timeline, RequestId(id), &stored) {
                tracing::warn!(%id, %error, "Unity delivery receipt could not be persisted");
            }
        }
        entry.completed = Some(Instant::now());
        entry.latest = frame;
        let session = entry.recipient;
        let frame = entry.frame(session);
        if retry.is_some() {
            state.retry = retry;
        }
        if state
            .games
            .last()
            .is_some_and(|peer| peer.session == session && !peer.stop.is_cancelled())
        {
            self.confirm_retry(&state, &api, session, uid);
            state.games.last().expect("locked game owner").send(frame);
        }
    }

    pub(in crate::game_link) fn shutdown(&self) {
        self.shutdown.cancel();
        self.disconnect_all();
    }
}

enum Completion {
    Reply(Value, Option<VoiceFile>),
    Frame(Value),
    Cartridge(Result<cartridge_runtime::Reply, cartridge_runtime::Failure>),
}

impl Completion {
    // The hub lock protects the final insertion check, history and UID publication.
    fn publish(
        self,
        api: &GameLinkServices,
        access: &Authority,
        route: &TaskRoute,
        uid: Uuid,
    ) -> Value {
        match self {
            Self::Frame(frame) => frame,
            Self::Reply(frame, audio) => {
                if let Some(file) = audio {
                    file.publish();
                }
                frame
            }
            Self::Cartridge(Err(cartridge_runtime::Failure::Generation)) => route.frame(
                uid,
                1,
                "FAILED_ON_GENERATION",
                json!({}),
                Some("Cartridge generation failed"),
            ),
            Self::Cartridge(outcome) => {
                match outcome.ok().and_then(|reply| {
                    let Authority::Cartridge(scope) = access else {
                        return None;
                    };
                    reply.commit_with(|character, before, after| {
                        scope.persist(api, character, before, after)
                    })
                }) {
                    Some(mut result) => {
                        result["response_protocol_version"] =
                            json!(crate::generation::RESPONSE_PROTOCOL_VERSION);
                        route.frame(uid, 1, "SUCCESS", result, None)
                    }
                    None => route.frame(
                        uid,
                        1,
                        "CANCELLED",
                        json!({}),
                        Some("Cartridge unavailable"),
                    ),
                }
            }
        }
    }
}

pub(super) enum Job {
    Request(RequestHandle),
    Cartridge(Box<cartridge_link::Generation>),
    Observe(Box<Observation>, OwnedMutexGuard<()>),
    Recovered(Value),
}

#[cfg(test)]
#[test]
fn virtual_generation_survives_disconnect_but_not_explicit_revocation() {
    let hub = Hub::default();
    let active = hub.state().virtual_generation.clone();
    hub.disconnect_all();
    assert!(!active.is_cancelled());
    hub.revoke_tasks();
    assert!(active.is_cancelled());
    let next = hub.state().virtual_generation.clone();
    assert!(!next.is_cancelled());
    hub.revoke_tasks();
    assert!(next.is_cancelled());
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
