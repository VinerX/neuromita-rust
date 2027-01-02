//! An explicit Rune retry is a new generation for the original player event.
//! A repeated create_task packet remains a read of the latest receipt.
use super::*;

pub(super) struct Failure {
    pub(super) uid: Uuid,
    pub(super) at: crate::timeline::ContextAnchor,
    pub(super) route: TaskRoute,
    pub(super) restored_character: Option<CharacterId>,
}

fn now_ms() -> Option<u64> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_millis()
        .try_into()
        .ok()
}

impl Failure {
    pub(super) fn checkpoint(&self, turn: TimelineTurn) -> Value {
        json!({
            "origin": self.route.retry.as_ref().map(|(origin, _)| origin),
            "owner": turn.owner, "generation": turn.selection.generation,
            "head": self.at.through, "time_ms": now_ms(),
        })
    }

    pub(super) fn current(&self, state: &State, api: &GameLinkServices) -> bool {
        let Some(entry) = state
            .uids
            .get(&self.uid)
            .and_then(|id| state.requests.get(id))
        else {
            return false;
        };
        entry.available(api)
            && entry.latest["status"] == "FAILED_ON_GENERATION"
            && api
                .timeline
                .lock()
                .is_ok_and(|timeline| timeline.anchor() == self.at)
    }
}

pub(super) enum ExactAttempt {
    Running(Uuid),
    Failed {
        uid: Uuid,
        turn: TimelineTurn,
        route: Box<TaskRoute>,
    },
}

impl Hub {
    // Reuse the admitted cause and audience. Replaying create_task would append the input again.
    pub(in crate::game_link::unity) fn retry_hardcore(
        self: &Arc<Self>,
        connection: Uuid,
        api: &Arc<GameLinkServices>,
        request: &str,
        failed: Uuid,
        expected: &HardcoreTurnScope,
    ) -> Result<(), &'static str> {
        let mut state = self.state();
        let id = request_identity(request);
        let entry = state.lookup(connection, failed, api).ok_or("expired")?;
        let Authority::Actor(access) = &entry.access else {
            return Err("actor required");
        };
        let Some(ExactAttempt::Failed { uid, turn, route }) = &state.hardcore else {
            return Err("not failed");
        };
        if *uid != failed
            || entry.uid != failed
            || state.uids.get(&failed) != Some(&id)
            || entry.latest["status"] != "FAILED_ON_GENERATION"
            || access.exact.as_ref() != Some(expected)
            || route.data["req_id"] != request
            || Access::capture(api, access.turn.character, access.exact.clone())
                .map_err(|_| "expired")?
                .turn
                != *turn
        {
            return Err("stale");
        }
        let fence = TimelineFence {
            selection: turn.selection,
            at: crate::timeline::ContextAnchor {
                branch_id: turn.selection.branch_id.0,
                through: turn.context_head,
            },
        };
        let mut route = (**route).clone();
        let handle = match route.hardcore.clone().ok_or("missing cause")? {
            ExactCommand::Reply(command) => api.chat.send(command.with_admission_fence(fence)),
            ExactCommand::React(command) => api.chat.send(command.with_admission_fence(fence)),
            ExactCommand::Initiate(command) => api.chat.send(command.with_admission_fence(fence)),
        }
        .map_err(|_| "admission rejected")?;
        let attempt = handle.id().0;
        route.data["hardcore_retry_of"] = json!(failed);
        let entry = state.requests.get_mut(&id).expect("locked Hardcore entry");
        entry.uid = attempt;
        entry.completed = None;
        entry.latest = route.frame(attempt, 0, "PENDING", json!({}), None);
        let pending = entry.frame(entry.recipient);
        state.hardcore = Some(ExactAttempt::Running(attempt));
        state.uids.remove(&failed);
        state.uids.insert(attempt, id);
        if let Some(peer) = state.owner(connection) {
            peer.send(pending);
        }
        tokio::spawn(self.clone().follow(
            api.clone(),
            Job::Request(handle),
            route,
            DeliveryAttempt {
                virtual_generation: state.virtual_generation.clone(),
                id,
                uid: attempt,
                durable: false,
                connection,
            },
        ));
        Ok(())
    }

    // Only the terminal holding this insertion may explicitly restart its latest failed turn.
    pub(in crate::game_link::unity) fn retry_cartridge(
        self: &Arc<Self>,
        connection: Uuid,
        api: &Arc<GameLinkServices>,
        request: &str,
        failed: Uuid,
        insertion: &str,
    ) -> Result<(), String> {
        let mut state = self.state();
        let id = request_identity(request);
        let entry = state
            .lookup(connection, failed, api)
            .ok_or("Cartridge task expired")?;
        let Authority::Cartridge(scope) = &entry.access else {
            return Err("Not a cartridge".into());
        };
        let scope = *scope;
        let session = entry.recipient;
        let (_, turn) = state
            .cartridge_attempt
            .as_ref()
            .filter(|(key, turn)| {
                *key == id && turn.request == request && turn.player_insertion() == Some(insertion)
            })
            .ok_or("Cartridge insertion changed")?;
        if entry.uid != failed
            || state.uids.get(&failed) != Some(&id)
            || entry.latest["status"] != "FAILED_ON_GENERATION"
        {
            return Err("Cartridge attempt unavailable".into());
        }
        let mut route = TaskRoute::new(
            &entry.latest["body"]["data"]["req_id"],
            &turn.character,
            &turn.event,
        );
        route.data["unity_retry_message_id"] =
            entry.latest["body"]["data"]["unity_retry_message_id"].clone();
        let turn = turn.clone();
        let State {
            requests,
            cartridges,
            ..
        } = &mut *state;
        let entry = requests.get_mut(&id).expect("locked cartridge task");
        let (_, generation) = cartridges.prepare(api, turn, &mut entry.receipt, Some(scope))?;
        let attempt = Uuid::new_v4();
        entry.uid = attempt;
        entry.completed = None;
        entry.latest = route.frame(attempt, 0, "PENDING", json!({}), None);
        let frame = entry.frame(session);
        state.uids.remove(&failed);
        state.uids.insert(attempt, id);
        state
            .owner(connection)
            .expect("locked cartridge owner")
            .send(frame);
        tokio::spawn(self.clone().follow(
            api.clone(),
            Job::Cartridge(Box::new(generation)),
            route,
            DeliveryAttempt {
                virtual_generation: state.virtual_generation.clone(),
                id,
                uid: attempt,
                durable: false,
                connection,
            },
        ));
        Ok(())
    }

    fn restore_failed_turn(
        state: &mut State,
        api: &GameLinkServices,
        config: &GameLinkConfig,
        proof: &RetryConfirmation,
        recipient: Uuid,
    ) -> Option<()> {
        let mut wire = proof.original_task.clone()?;
        if wire["action"] != "create_task"
            || wire["req_id"] != proof.req_id
            || state.requests.len() >= config.max_requests_per_session
        {
            return None;
        }
        let receipt = cartridge_runtime::Receipt::capture(&mut wire).ok()?;
        let mut task = Task::deserialize(&wire).ok()?;
        let id = task.req_id;
        let intent = task.sandbox_input().ok()??;
        if !matches!(task.kind.as_str(), "answer" | "react")
            || task.exact_scope().ok()?.is_some()
            || task.character == CharacterId::GameMaster
            || task.character.runtime_profile().visual_novel
            || [id, proof.failed]
                .iter()
                .any(|key| state.requests.contains_key(key) || state.uids.contains_key(key))
        {
            return None;
        }
        // Never reconstruct a camera or TV observation from stale frames or file paths.
        if [
            "image_source",
            "image_manifest_path",
            "tv_observation",
            "desktop_mode",
        ]
        .iter()
        .any(|key| task.context.get(*key).is_some_and(|v| !v.is_null()))
            || task
                .context
                .get("image_base64_list")
                .is_some_and(|v| !v.is_null() && v != &json!([]))
        {
            return None;
        }
        let fingerprint = player_fingerprint(&wire).ok()?;
        let access = Access::capture(api, task.character, None).ok()?;
        task.extract_directives(access.game_master_enabled);
        let (mut frame, at) = {
            let timeline = api.timeline.lock().ok()?;
            let frame = timeline
                .stored_unity_failure(id, access.turn, &fingerprint)
                .ok()?;
            let at = timeline
                .unity_retry_anchor(task.character, RequestId(id), intent)
                .ok()?;
            (frame, at)
        };
        let checkpoint = frame.as_object_mut()?.remove("_retry_checkpoint")?;
        if frame["status"] != "FAILED_ON_GENERATION"
            || frame["uid"] != json!(proof.failed)
            || frame["body"]["data"]["req_id"] != proof.req_id
            || checkpoint["origin"] != json!(proof.origin)
            || checkpoint["owner"] != json!(access.turn.owner)
            || checkpoint["generation"] != access.turn.selection.generation
            || checkpoint["head"] != at.through
        {
            return None;
        }
        let age = std::time::Duration::from_millis(
            now_ms()?.checked_sub(checkpoint["time_ms"].as_u64()?)?,
        );
        if age >= config.disconnected_session_ttl {
            return None;
        }
        let completed = Instant::now().checked_sub(age)?;
        let context = task.game_context(None).ok()?;
        context.scene.as_ref()?;
        let source = RequestSource::Game(recipient);
        let audience = task.response_audience(Some(&task.sender));
        let command = match intent {
            TurnIntent::Reply(event) => SandboxRetry::Reply(
                ReplyRequest::new(task.character, event, source)
                    .with_audience(audience)
                    .with_game_context(retry_context(context)),
            ),
            TurnIntent::React(_) => SandboxRetry::PrivateReaction(task.reaction_request(
                source,
                audience,
                retry_context(context),
            )),
            TurnIntent::Initiate => return None,
        };
        // A verified failure stored before private reactions had keys may lack one.
        mark_private_reaction(&mut frame["body"]["data"], Some(intent));
        let mut route = TaskRoute::new(&proof.req_id, task.character.as_str(), &task.kind);
        route.data = frame["body"]["data"].clone();
        route.retry = Some((proof.origin, command));
        let uid = proof.failed;
        state.requests.insert(
            id,
            Entry {
                receipt,
                uid,
                recipient,
                access: Authority::Actor(access),
                latest: frame,
                completed: Some(completed),
                revoked: false,
            },
        );
        state.uids.insert(uid, id);
        state.retry = Some(Failure {
            at,
            route,
            uid,
            restored_character: Some(task.character),
        });
        Some(())
    }

    // A reconnect may re-enable a manual retry, never create a new turn or replay an action.
    pub(in crate::game_link::unity) fn resume_retry(
        &self,
        connection: Uuid,
        api: &GameLinkServices,
        config: &GameLinkConfig,
        proof: RetryConfirmation,
    ) {
        let mut state = self.state();
        let Some(peer) = state.owner(connection) else {
            return;
        };
        let recipient = peer.session;
        if state.retry.is_none() {
            if Self::restore_failed_turn(&mut state, api, config, &proof, recipient).is_some() {
                self.confirm_retry(&state, api, recipient, proof.failed);
            }
            return;
        }
        let Some(failure) = &state.retry else { return };
        if failure.uid != proof.failed
            || failure.route.data["req_id"] != proof.req_id
            || failure
                .route
                .retry
                .as_ref()
                .is_none_or(|(origin, _)| *origin != proof.origin)
        {
            return;
        }
        let id = request_identity(&proof.req_id);
        let Some(entry) = state.requests.get(&id) else {
            return;
        };
        if entry.uid != proof.failed || entry.recipient == recipient {
            return;
        }
        if matches!(
            failure.route.retry,
            Some((_, SandboxRetry::PrivateReaction(_)))
        ) && let Some(mut wire) = proof.original_task
            && cartridge_runtime::Receipt::capture(&mut wire)
                .and_then(|incoming| entry.receipt.check_retry(&incoming))
                .is_err()
        {
            return;
        }
        if entry
            .completed
            .is_none_or(|at| at.elapsed() >= config.disconnected_session_ttl)
            || !failure.current(&state, api)
        {
            self.clear_retry(&mut state);
            return;
        }
        state
            .requests
            .get_mut(&id)
            .expect("locked failed request")
            .recipient = recipient;
        self.confirm_retry(&state, api, recipient, proof.failed);
    }

    // Only the owner of the verified wire request may receive a new attempt.
    pub(super) fn confirm_retry(
        &self,
        state: &State,
        api: &GameLinkServices,
        recipient: Uuid,
        uid: Uuid,
    ) {
        let Some(failure) = state.retry.as_ref().filter(|failure| failure.uid == uid) else {
            return;
        };
        let Some((origin, _)) = &failure.route.retry else {
            return;
        };
        let next = failure.current(state, api).then_some(UnityRetry {
            origin: *origin,
            recipient,
            failed: uid,
            restored_character: failure.restored_character,
        });
        self.retry_available.send_if_modified(|old| {
            if *old == next {
                return false;
            }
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
        self: &Arc<Self>,
        session: Uuid,
        failed: Uuid,
    ) -> Result<Uuid, String> {
        let runtime = tokio::runtime::Handle::try_current().map_err(|e| e.to_string())?;
        let mut state = self.state();
        if self
            .retry_available
            .borrow()
            .is_none_or(|b| b.recipient != session || b.failed != failed)
        {
            return Err("Unity retry is no longer available".into());
        }
        let peer = state
            .games
            .last()
            .filter(|p| p.session == session && !p.stop.is_cancelled())
            .ok_or("Unity session is no longer active")?;
        let connection = peer.connection;
        let api = peer.api.upgrade().ok_or("GameLink stopped")?;
        let id = *state.uids.get(&failed).ok_or("Unknown Unity attempt")?;
        let entry = state
            .lookup(connection, failed, &api)
            .ok_or("Unity turn expired")?;
        let failure = state
            .retry
            .as_ref()
            .filter(|failure| failure.uid == failed)
            .ok_or("No failed generation for this turn")?;
        let (_, command) = failure
            .route
            .retry
            .as_ref()
            .ok_or("No original reply context")?;
        let Authority::Actor(access) = &entry.access else {
            return Err("Not an actor turn".into());
        };
        if access.exact.is_some()
            || entry.uid != failed
            || entry.latest["status"] != "FAILED_ON_GENERATION"
        {
            return Err("This Unity turn cannot be retried".into());
        }

        // Serialize the durable claim and the UID swap with delivery and duplicate packets.
        let attempt = Uuid::new_v4();
        let fence = {
            let timeline = api.timeline.lock().map_err(|_| "timeline poisoned")?;
            timeline
                .assert_turn(access.turn)
                .map_err(|e| e.to_string())?;
            let at = timeline.anchor();
            if at != failure.at {
                return Err("The conversation has advanced".into());
            }
            timeline
                .begin_unity_retry(id, failed, attempt, access.turn, at, command.intent())
                .map_err(|e| e.to_string())?;
            TimelineFence {
                at,
                selection: access.turn.selection,
            }
        };
        // The fence guards admission. This is a live turn and must still run prompt initialization.
        let submitted = match command.clone() {
            SandboxRetry::Reply(reply) => api.chat.unity_player_reply(
                reply.for_game_retry(session, fence),
                None,
                RequestId(attempt),
            ),
            SandboxRetry::PrivateReaction(reaction) => api
                .chat
                .unity_player_reaction(reaction.for_game_retry(session, fence), RequestId(attempt)),
        };
        let handle = match submitted {
            Ok(handle) => handle,
            Err(error) => {
                finish_player_task(&api.timeline, RequestId(id), &entry.latest)
                    .map_err(|e| e.to_string())?;
                return Err(error.to_string());
            }
        };
        let mut route = failure.route.clone();
        if let Some((owner, _)) = &mut route.retry {
            *owner = session;
        }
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
        runtime.spawn(self.clone().follow(
            api,
            Job::Request(handle),
            route,
            DeliveryAttempt {
                virtual_generation: state.virtual_generation.clone(),
                id,
                uid: attempt,
                durable: true,
                connection,
            },
        ));
        Ok(attempt)
    }
}
