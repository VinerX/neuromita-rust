//! Unity system turns have no player utterance. Only a Mita flush is a
//! conversation turn. An observation produces a volatile control reply.
use super::delivery::Job;
use super::*;
use crate::{
    character::{CharacterContext, GenerationFocus, character_definition},
    game_context::unity_prompt::{has_runtime_events, neutralize, visible_to},
    generation::{GenerationRequest, PreparedPrompt, ProposedResponse, ResponseSegment},
    request::TurnIntent,
    timeline::{ContextAnchor, selection::TimelineTurn, view::MitaView},
};
use tokio::sync::Mutex as AsyncMutex;

pub(super) fn prepare(
    api: &GameLinkServices,
    session: Uuid,
    turn: TimelineTurn,
    task: &Task,
    observation: &Arc<AsyncMutex<()>>,
) -> Result<Job, String> {
    let character = task.character;
    let observe = task.kind == "game_master_observe";
    if observe != (character == CharacterId::GameMaster) || !visible_to(&task.data, character) {
        return Err("invalid Unity service recipient".into());
    }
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
    } else if has_runtime_events(task.context.get("runtime_events"), character) {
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
        let request = observation_request(api, turn, at, runtime, instruction)?;
        Ok(Job::Observe(Box::new(request), permit))
    } else {
        let fence = {
            let mut timeline = api.timeline.lock().map_err(|_| "timeline poisoned")?;
            if timeline.anchor() != at {
                return Err("stale Unity flush anchor".into());
            }
            task.record_runtime_events(&mut timeline, turn)?
        };
        let request = InitiateRequest::new(character, instruction, RequestSource::Game(session))
            .with_game_context(runtime)
            .with_admission_fence(fence);
        let handle = api.chat.send(request).map_err(|e| e.to_string())?;
        Ok(Job::Request(handle))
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

pub(super) fn control_reply(proposal: &ProposedResponse) -> Value {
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
