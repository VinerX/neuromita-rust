//! Durable, branch-local reservations for the player's voluntary interactions.
use super::{
    SessionTimeline,
    domain::{ActorKey, AppendGuard, EventDraft, EventKind, TimelineError},
};
use crate::{
    character::CharacterRegistry,
    identity::{CharacterId, EventId},
    relationships::{self, IslandSource, Permission, PlayerAccess, PlayerProjection},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Reserve,
    Confirm,
    Cancel,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Transition {
    owner: ActorKey,
    grant: EventId,
    interaction: String,
    operation: Uuid,
    phase: Phase,
}

#[derive(Deserialize)]
struct Request {
    session: Uuid,
    branch: Uuid,
    character: CharacterId,
    operation: Option<Uuid>,
    owner: Option<Uuid>,
    generation: Option<u64>,
    revision: Option<u64>,
    relationship_time_ms: Option<u64>,
    interaction: Option<String>,
    phase: Option<Phase>,
}

impl SessionTimeline {
    // Fulfilment is world history. Hiding and revealing a memory cannot refund a spent grant.
    fn transitions(&self, owner: ActorKey, through: u64) -> Result<Vec<Transition>, TimelineError> {
        let mut result = Vec::new();
        for fact in self.store.world(self.branch)? {
            if fact.sequence > through || fact.draft.kind != EventKind::PlayerPermissionTransition {
                continue;
            }
            let step: Transition = serde_json::from_value(
                fact.draft
                    .payload
                    .get("permission")
                    .cloned()
                    .ok_or(TimelineError::Invalid("missing permission transition"))?,
            )
            .map_err(|_| TimelineError::Invalid("invalid permission transition"))?;
            if step.owner == owner {
                result.push(step);
            }
        }
        Ok(result)
    }

    pub(crate) fn settle_player_projection(
        &self,
        projection: &mut PlayerProjection,
        owner: ActorKey,
        through: u64,
    ) -> Result<(), TimelineError> {
        if projection.grants.is_empty() {
            return Ok(());
        }
        let history = self.transitions(owner, through)?;
        for (action, grant) in &projection.grants {
            let last = history
                .iter()
                .rev()
                .find(|step| step.grant == *grant && step.interaction == *action);
            if last.is_some_and(|step| step.phase != Phase::Cancel) {
                if action == "carry" {
                    projection.state.carry = Some(Permission::Ask);
                } else {
                    projection
                        .state
                        .permissions
                        .insert(action.clone(), Permission::Ask);
                }
            }
        }
        Ok(())
    }

    pub(crate) fn player_access_command(&mut self, wire: &Value) -> Result<Value, TimelineError> {
        let req: Request = serde_json::from_value(wire.clone())
            .map_err(|_| TimelineError::Invalid("invalid player access command"))?;
        self.assert_sandbox_write()?;
        self.assert_gameplay_ready()?;
        if req.character == CharacterId::GameMaster
            || req.session != self.session.0
            || req.branch != self.branch.0
        {
            return Err(TimelineError::Conflict);
        }
        let turn = self.current_primary_turn(req.character)?;
        let at = self.anchor();
        if turn.context_head != at.through || turn.selection != self.selection() {
            return Err(TimelineError::ConcurrentWrite);
        }
        let same_owner = req.owner == Some(turn.owner.actor.0)
            && req.generation == Some(turn.selection.generation);
        if req.phase.is_none() && same_owner && req.revision == Some(at.through) {
            return Ok(json!({"unchanged":true}));
        }
        let current = self
            .inspect_context_at(req.character, at)
            .map_err(TimelineError::Storage)?;
        let mut projection = relationships::project(
            &current.known,
            &current.view,
            turn.owner,
            IslandSource::active(&current.memories, CharacterRegistry::now_unix_ms()),
        )?;
        projection.time_ms = req.relationship_time_ms;
        let Some(phase) = req.phase else {
            self.settle_player_projection(&mut projection, turn.owner, at.through)?;
            let access = PlayerAccess::accepted(turn, at.through, projection, None);
            return Ok(json!({"player_access":access}));
        };
        let (Some(operation), Some(interaction)) = (req.operation, req.interaction) else {
            return Err(TimelineError::Invalid("missing operation or interaction"));
        };
        if !same_owner || operation.is_nil() {
            return Err(TimelineError::Conflict);
        }
        let history = self.transitions(turn.owner, at.through)?;
        let previous = history.iter().rev().find(|s| s.operation == operation);
        if let Some(prior) = previous {
            if prior.interaction != interaction {
                return Err(TimelineError::Conflict);
            }
            if prior.phase == phase {
                return Ok(json!({"operation":operation,"phase":phase,"duplicate":true}));
            }
        }
        let grant = match (phase, previous) {
            (Phase::Reserve, None) => {
                if req.revision != Some(at.through) {
                    return Err(TimelineError::ConcurrentWrite);
                }
                if projection.overridden(&interaction, req.relationship_time_ms) {
                    return Err(TimelineError::Conflict);
                }
                let grant = *projection
                    .grants
                    .get(&interaction)
                    .ok_or(TimelineError::Conflict)?;
                if history
                    .iter()
                    .rev()
                    .find(|s| s.grant == grant && s.interaction == interaction)
                    .is_some_and(|s| s.phase != Phase::Cancel)
                {
                    return Err(TimelineError::Conflict);
                }
                grant
            }
            (Phase::Confirm | Phase::Cancel, Some(prior)) if prior.phase == Phase::Reserve => {
                prior.grant
            }
            _ => return Err(TimelineError::Conflict),
        };
        let step = Transition {
            owner: turn.owner,
            grant,
            interaction,
            operation,
            phase,
        };
        let mut draft = EventDraft::new(EventKind::PlayerPermissionTransition);
        draft.payload.insert("permission".into(), json!(step));
        self.store.append_sandbox(
            self.branch,
            at.through,
            &format!(
                "permission:{operation}:{}",
                if phase == Phase::Reserve {
                    "reserve"
                } else {
                    "finish"
                }
            ),
            json!(step),
            vec![draft],
            AppendGuard {
                selection_generation: turn.selection.generation,
                context: Some((req.character, turn.context_epoch, None)),
                accepted_reply_revision: None,
            },
        )?;
        Ok(json!({"operation":operation,"phase":phase,"duplicate":false}))
    }
}
