//! An explicit Rune retry is a new generation for the original player event.
//! A repeated create_task packet remains a read of the latest receipt.
use super::*;

pub(super) struct Failure {
    pub(super) uid: Uuid,
    pub(super) at: crate::timeline::ContextAnchor,
    pub(super) route: TaskRoute,
}

impl Failure {
    pub(super) fn current(&self, state: &State, api: &GameLinkServices) -> bool {
        let Some(entry) = state.uids.get(&self.uid).and_then(|id| state.requests.get(id)) else {
            return false;
        };
        entry.available(api) && entry.latest["status"] == "FAILED_ON_GENERATION"
            && api.timeline.lock().is_ok_and(|timeline| timeline.anchor() == self.at)
    }
}

impl Hub {
    // Only the terminal holding this insertion may explicitly restart its latest failed turn.
    pub(in crate::game_link::unity) fn retry_cartridge(
        self: &Arc<Self>, connection: Uuid, api: &Arc<GameLinkServices>,
        request: &str, failed: Uuid, insertion: &str,
    ) -> Result<(), String> {
        let mut state = self.state();
        let id = request_identity(request);
        let entry = state.lookup(connection, failed, api).ok_or("Cartridge task expired")?;
        let Authority::Cartridge(scope) = &entry.access else { return Err("Not a cartridge".into()) };
        let scope = *scope;
        let session = entry.recipient;
        let (_, turn) = state.cartridge_attempt.as_ref().filter(|(key, turn)| {
            *key == id && turn.request == request && turn.player_insertion() == Some(insertion)
        }).ok_or("Cartridge insertion changed")?;
        if entry.uid != failed || state.uids.get(&failed) != Some(&id)
            || entry.latest["status"] != "FAILED_ON_GENERATION"
        {
            return Err("Cartridge attempt unavailable".into());
        }
        let mut route = TaskRoute::new(&entry.latest["body"]["data"]["req_id"], &turn.character, &turn.event);
        route.data["unity_retry_message_id"] = entry.latest["body"]["data"]["unity_retry_message_id"].clone();
        let turn = turn.clone();
        let State { requests, cartridges, .. } = &mut *state;
        let entry = requests.get_mut(&id).expect("locked cartridge task");
        let (_, generation) = cartridges.prepare(api, turn, &mut entry.receipt, Some(scope))?;
        let attempt = Uuid::new_v4();
        entry.uid = attempt;
        entry.completed = None;
        entry.latest = route.frame(attempt, 0, "PENDING", json!({}), None);
        let frame = entry.frame(session);
        state.uids.remove(&failed);
        state.uids.insert(attempt, id);
        state.owner(connection).expect("locked cartridge owner").send(frame);
        tokio::spawn(self.clone().follow(api.clone(), Job::Cartridge(Box::new(generation)),
            route, id, attempt, false, connection));
        Ok(())
    }

    // A reconnect may re-enable a manual retry, never create a new turn or replay an action.
    pub(in crate::game_link::unity) fn resume_retry(
        &self, connection: Uuid, api: &GameLinkServices, config: &GameLinkConfig, proof: RetryConfirmation,
    ) {
        let mut state = self.state();
        let Some(peer) = state.owner(connection) else { return };
        let recipient = peer.session;
        let Some(failure) = &state.retry else { return };
        if failure.uid != proof.failed || failure.route.data["req_id"] != proof.req_id
            || failure.route.retry.as_ref().is_none_or(|(origin, _)| *origin != proof.origin)
        {
            return;
        }
        let id = request_identity(&proof.req_id);
        let Some(entry) = state.requests.get(&id) else { return };
        if entry.uid != proof.failed || entry.recipient == recipient { return; }
        if entry.completed.is_none_or(|at| at.elapsed() >= config.disconnected_session_ttl)
            || !failure.current(&state, api)
        {
            self.clear_retry(&mut state);
            return;
        }
        state.requests.get_mut(&id).expect("locked failed request").recipient = recipient;
        self.confirm_retry(&state, api, recipient, proof.failed);
    }

    // Only the owner of the verified wire request may receive a new attempt.
    pub(super) fn confirm_retry(&self, state: &State, api: &GameLinkServices, recipient: Uuid, uid: Uuid) {
        let Some(failure) = state.retry.as_ref().filter(|failure| failure.uid == uid) else { return };
        let Some((origin, _)) = &failure.route.retry else { return };
        let next = failure.current(state, api).then_some(UnityRetry { origin: *origin, recipient, failed: uid });
        self.retry_available.send_if_modified(|old| {
            if *old == next { return false; }
            *old = next;
            true
        });
    }

    pub(super) fn clear_retry(&self, state: &mut State) {
        if state.retry.take().is_some() {
            self.retry_available.send_replace(None);
        }
    }

    pub(in crate::game_link) fn observe_retry(&self) -> watch::Receiver<Option<UnityRetry>> {
        self.retry_available.subscribe()
    }

    pub(in crate::game_link) fn retry_reply(
        self: &Arc<Self>, session: Uuid, failed: Uuid,
    ) -> Result<Uuid, String> {
        let runtime = tokio::runtime::Handle::try_current().map_err(|e| e.to_string())?;
        let mut state = self.state();
        if self.retry_available.borrow().is_none_or(|b| b.recipient != session || b.failed != failed) {
            return Err("Unity retry is no longer available".into());
        }
        let peer = state.games.last().filter(|p| p.session == session && !p.stop.is_cancelled())
            .ok_or("Unity session is no longer active")?;
        let connection = peer.connection;
        let api = peer.api.upgrade().ok_or("GameLink stopped")?;
        let id = *state.uids.get(&failed).ok_or("Unknown Unity attempt")?;
        let entry = state.lookup(connection, failed, &api).ok_or("Unity turn expired")?;
        let failure = state.retry.as_ref().filter(|failure| failure.uid == failed)
            .ok_or("No failed generation for this turn")?;
        let (_, reply) = failure.route.retry.as_ref().ok_or("No original reply context")?;
        let Authority::Actor(access) = &entry.access else { return Err("Not an actor turn".into()) };
        if access.exact.is_some() || entry.uid != failed
            || entry.latest["status"] != "FAILED_ON_GENERATION"
        {
            return Err("This Unity turn cannot be retried".into());
        }

        // Serialize the durable claim and the UID swap with delivery and duplicate packets.
        let attempt = Uuid::new_v4();
        let fence = {
            let timeline = api.timeline.lock().map_err(|_| "timeline poisoned")?;
            timeline.assert_turn(access.turn).map_err(|e| e.to_string())?;
            let at = timeline.anchor();
            if at != failure.at {
                return Err("The conversation has advanced".into());
            }
            timeline.begin_unity_retry(id, failed, attempt, access.turn, at).map_err(|e| e.to_string())?;
            TimelineFence { at, selection: access.turn.selection }
        };
        // The fence guards admission. This is a live turn and must still run prompt initialization.
        let request = reply.clone().for_game_retry(session, fence);
        let handle = match api.chat.unity_player_reply(request, None, RequestId(attempt)) {
            Ok(handle) => handle,
            Err(error) => {
                finish_player_task(&api.timeline, RequestId(id), &entry.latest).map_err(|e| e.to_string())?;
                return Err(error.to_string());
            }
        };
        let mut route = failure.route.clone();
        if let Some((owner, _)) = &mut route.retry { *owner = session; }
        let pending = route.frame(attempt, 0, "PENDING", json!({}), None);
        let entry = state.requests.get_mut(&id).expect("locked Unity entry");
        entry.uid = attempt;
        entry.completed = None;
        entry.latest = pending;
        let frame = entry.frame(session);
        self.clear_retry(&mut state);
        state.uids.remove(&failed);
        state.uids.insert(attempt, id);
        if let Some(peer) = state.owner(connection) {
            peer.send(frame);
        }
        runtime.spawn(self.clone().follow(api, Job::Request(handle), route, id, attempt, true, connection));
        Ok(attempt)
    }
}
