//! Unity system turns have no player utterance. Only a Mita flush is a
//! conversation turn. An observation produces a volatile control reply.
use super::delivery::Job;
use super::*;
use crate::{
    game_context::unity_prompt::{has_runtime_events, visible_to},
    generation::ResponseSegment,
    request::unity_service::{ServiceContext, ServiceInput, observation_request},
    timeline::{ContextAnchor, selection::TimelineTurn},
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
    if turn.character != character || !visible_to(&task.data, character) {
        return Err("invalid Unity service recipient".into());
    }
    let at = ContextAnchor {
        branch_id: turn.selection.branch_id.0,
        through: turn.context_head,
    };
    let input = if observe {
        ServiceInput::Observe(task.text(&["command", "instruction", "message"]))
    } else {
        ServiceInput::Flush {
            message: task.text(&["message"]),
            has_events: !task.directives.is_empty()
                || has_runtime_events(task.context.get("runtime_events"), character),
        }
    };
    let ServiceContext {
        runtime,
        instruction,
    } = input.prepare(character, task.game_context(None)?)?;
    if observe {
        let permit = observation
            .clone()
            .try_lock_owned()
            .map_err(|_| "GameMaster observation already active")?;
        let request = observation_request(&api.chat, turn, runtime, instruction)?;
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

pub(super) fn control_reply(segments: Vec<ResponseSegment>) -> Value {
    // Unity rejects whitespace-only results before executing GM intents. A
    // machine-readable list describes the proposal without claiming execution.
    let kinds = segments
        .iter()
        .flat_map(|s| s.intents.iter().map(|i| &i.kind))
        .collect::<Vec<_>>();
    json!({"response_protocol_version": crate::generation::RESPONSE_PROTOCOL_VERSION,
        "response": json!(kinds).to_string(), "segments": segments, "GM_READ": false, "GM_VOICE": false})
}
