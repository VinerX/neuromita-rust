//! Unity system turns have no player utterance. Only a Mita flush is a
//! conversation turn. An observation produces a volatile control reply.
use super::*;
use crate::{
    character::{CharacterContext, GenerationFocus, character_definition},
    game_context::unity_prompt::{has_runtime_events, neutralize, visible_to},
    generation::{GenerationRequest, PreparedPrompt, ProposedResponse, ResponseSegment},
    request::TurnIntent,
    timeline::{ContextAnchor, selection::TimelineTurn, view::MitaView},
};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard, watch};

pub(super) struct Dispatch<'a> {
    pub api: &'a Arc<GameLinkServices>,
    pub lease: &'a ConnectionLease,
    pub session: Uuid,
    pub tx: &'a mpsc::Sender<Value>,
    pub max: usize,
}

fn capture(api: &GameLinkServices, character: CharacterId) -> Result<TimelineTurn, String> {
    let settings = api
        .settings
        .snapshot_all()
        .map_err(|_| "settings unavailable")?;
    if !settings.values.game_link.enabled || settings.values.game_link.ignore_requests {
        return Err("Blocked by settings".into());
    }
    if api.desktop.owns(character) {
        return Err("character is on desktop".into());
    }
    let timeline = api.timeline.lock().map_err(|_| "timeline poisoned")?;
    timeline
        .assert_game_scope(character, None)
        .and_then(|_| timeline.assert_gameplay_ready())
        .and_then(|_| timeline.assert_selection(timeline.selection()))
        .and_then(|_| timeline.capture_turn(character, None, timeline.anchor()))
        .map_err(|e| e.to_string())
}

fn validate(api: &GameLinkServices, turn: TimelineTurn) -> Result<(), String> {
    let now = capture(api, turn.character)?;
    if now.selection != turn.selection
        || now.owner != turn.owner
        || now.context_epoch != turn.context_epoch
    {
        return Err("Unity service turn has expired".into());
    }
    Ok(())
}

enum Job {
    Flush(RequestHandle),
    Observe(Box<GenerationRequest>, OwnedMutexGuard<()>),
}

impl Dispatch<'_> {
    pub(super) async fn start(
        self,
        task: Task,
        route: TaskRoute,
        wire: Value,
        receipt: Option<(Value, Receipt)>,
        observation: &Arc<AsyncMutex<()>>,
    ) -> io::Result<()> {
        if let Some((fingerprint, receipt)) = receipt {
            let frame = match receipt {
                Receipt::UnityService(turn, latest) if wire == fingerprint => {
                    match validate(self.api, turn) {
                        Ok(()) => refresh_voice_path(latest.borrow().clone()),
                        Err(e) => route.rejected(e),
                    }
                }
                _ => route.rejected("task request identity was reused for another turn"),
            };
            return send(self.tx, frame).await;
        }
        let (turn, job) = match self.prepare(&task, observation) {
            Ok(job) => job,
            Err(e) => return send(self.tx, route.rejected(e)).await,
        };
        let uid = match &job {
            Job::Flush(handle) => handle.id().0,
            Job::Observe(..) => Uuid::new_v4(),
        };
        let pending = route.frame(uid, 0, "PENDING", json!({}), None);
        let (latest, receiver) = watch::channel(pending.clone());
        let session = self.session;
        let sessions = self.lease.sessions.clone();
        if let Err(e) = sessions.record(
            session,
            task.req_id,
            wire,
            Receipt::UnityService(turn, receiver),
            self.max,
        ) {
            if let Job::Flush(handle) = job {
                handle.cancel();
            }
            return send(self.tx, route.rejected(e)).await;
        }
        let api = self.api.clone();
        let connection = self.lease.connection;
        let stop = self.lease.stop.clone();
        if let Err(e) = send(self.tx, pending).await {
            if let Job::Flush(handle) = job {
                handle.cancel();
            }
            return Err(e);
        }
        tokio::spawn(async move {
            let active = || sessions.is_active(session, connection) && !stop.is_cancelled();
            let aborted = |reason: &str| route.frame(uid, 1, "ABORTED", json!({}), Some(reason));
            let flush = match &job {
                Job::Flush(handle) => Some(handle.clone()),
                _ => None,
            };
            let result = tokio::select! {
                biased;
                _ = stop.cancelled() => {
                    if let Some(handle) = flush { handle.cancel(); }
                    return;
                }
                frame = async {
                    match job {
                        Job::Flush(handle) => match handle.wait().await {
                            Ok(snapshot) => route.update(&snapshot),
                            Err(_) => aborted("Unity flush stopped before completion"),
                        },
                        Job::Observe(request, _permit) => {
                            if !active() || validate(&api, turn).is_err() {
                                return aborted("Unity observation expired");
                            }
                            match api.generator.generate(*request).await {
                                Ok(proposal) => route.frame(uid, 1, "SUCCESS", control_reply(&proposal), None),
                                Err(_) => route.frame(uid, 1, "FAILED_ON_GENERATION", json!({}), Some("GameMaster observation failed")),
                            }
                        }
                    }
                } => frame,
            };
            if active() {
                let frame = validate(&api, turn).map_or_else(|e| aborted(&e), |_| result);
                latest.send_replace(frame.clone());
                sessions.push(session, frame).await;
            }
        });
        Ok(())
    }

    fn prepare(
        &self,
        task: &Task,
        observation: &Arc<AsyncMutex<()>>,
    ) -> Result<(TimelineTurn, Job), String> {
        self.lease.sessions.can_record(self.session, self.max)?;
        let character = task.character;
        let observe = task.kind == "game_master_observe";
        if observe != (character == CharacterId::GameMaster) || !visible_to(&task.data, character) {
            return Err("invalid Unity service recipient".into());
        }
        let turn = capture(self.api, character)?;
        let at = ContextAnchor {
            branch_id: turn.selection.branch_id.0,
            through: turn.context_head,
        };
        let mut runtime = task.game_context(None)?;
        if runtime.executor != GameExecutor::Unity {
            return Err("service task requires Unity scene context".into());
        }
        let instruction = if observe {
            task.text(&["command", "instruction", "message"]).unwrap_or(
                "Review the active conversation and emit only the structured GameMaster intents needed to correct or guide it.")
        } else if let Some(message) = task.text(&["message"]) {
            message
        } else if has_runtime_events(&runtime, character) {
            "React to the accumulated Unity runtime events."
        } else {
            return Err("No runtime events or instruction to flush".into());
        };
        let instruction = neutralize(instruction);
        Arc::make_mut(&mut runtime)
            .world
            .insert("unity_system_input".into(), json!(instruction));
        runtime.validate()?;
        if observe {
            let permit = observation
                .clone()
                .try_lock_owned()
                .map_err(|_| "GameMaster observation already active")?;
            let request = observation_request(self.api, turn, at, runtime, instruction)?;
            Ok((turn, Job::Observe(Box::new(request), permit)))
        } else {
            let request =
                InitiateRequest::new(character, instruction, RequestSource::Game(self.session))
                    .with_game_context(runtime)
                    .with_admission_fence(TimelineFence {
                        at,
                        selection: turn.selection,
                    });
            let handle = self.api.chat.send(request).map_err(|e| e.to_string())?;
            Ok((turn, Job::Flush(handle)))
        }
    }
}

// Capture the configured prompt and provider at the actual owner/branch, without
// loading a character's conversation, memory, attachments or mutable variables.
fn observation_request(
    api: &GameLinkServices,
    turn: TimelineTurn,
    anchor: ContextAnchor,
    runtime: Arc<GameRuntimeContext>,
    instruction: String,
) -> Result<GenerationRequest, String> {
    let character = turn.character;
    let intent = TurnIntent::Initiate;
    let (_, preset, prompt) = api
        .chat
        .capture_model(character, intent)
        .map_err(|e| e.to_string())?;
    let definition = character_definition(character);
    let variables = std::collections::BTreeMap::from([
        ("CHARACTER_ID".to_owned(), json!(character)),
        ("CURRENT_INPUT".to_owned(), json!(instruction)),
        ("GM_INSTRUCTION".to_owned(), json!("")),
    ]);
    let rendered = prompt
        .as_ref()
        .map(|snapshot| snapshot.render(variables.clone(), "main_template.txt"))
        .transpose()
        .map_err(|e| e.to_string())?;
    let context = CharacterContext {
        character_id: character,
        description: definition.description.into(),
        prompt: definition.prompt.into(),
        runtime_context: Some(runtime),
        variables,
        state: Default::default(),
        working_state: Default::default(),
        memories: Vec::new(),
        memory_islands: Vec::new(),
        memory_relations: Vec::new(),
        reminders: Vec::new(),
        game: None,
        game_guard: None,
        game_key: None,
        view: MitaView::from_known(turn.selection.branch_id, turn.context_head, character, &[]),
        current_input: instruction.into(),
        focus: GenerationFocus {
            intent,
            reaction: None,
        },
        anchor,
        turn,
    };
    Ok(GenerationRequest::new(context, preset, None)
        .with_prompt(rendered.map(|p| PreparedPrompt::new(p.set_name, p.stable, p.context)))
        .with_post_dsl(prompt.and_then(|p| p.post_dsl())))
}

fn control_reply(proposal: &ProposedResponse) -> Value {
    let segments: Vec<_> = proposal
        .segments()
        .iter()
        .filter_map(|segment| {
            let intents: Vec<_> = segment
                .intents
                .iter()
                .filter_map(|intent| {
                    let message = intent.payload.get("message")?.as_str()?.trim();
                    if message.is_empty() {
                        return None;
                    }
                    let mut payload = Map::from_iter([("message".to_owned(), json!(message))]);
                    match intent.kind.as_str() {
                        "dialogue.send_system_message" => {
                            let target = CharacterId::parse(
                                intent.payload.get("character")?.as_str()?.trim(),
                            )?;
                            if target == CharacterId::GameMaster {
                                return None;
                            }
                            payload.insert("character".to_owned(), json!(target));
                        }
                        "dialogue.broadcast_system_message" => {}
                        _ => return None,
                    }
                    Some(crate::generation::SegmentIntent {
                        kind: intent.kind.clone(),
                        payload,
                    })
                })
                .collect();
            (!intents.is_empty()).then(|| ResponseSegment {
                intents,
                ..Default::default()
            })
        })
        .collect();
    // Unity rejects whitespace-only results before executing GM intents. A
    // machine-readable list describes the proposal without claiming execution.
    let kinds = segments
        .iter()
        .flat_map(|s| s.intents.iter().map(|i| &i.kind))
        .collect::<Vec<_>>();
    json!({"response_protocol_version": crate::generation::RESPONSE_PROTOCOL_VERSION,
        "response": json!(kinds).to_string(), "segments": segments, "GM_READ": false, "GM_VOICE": false})
}
