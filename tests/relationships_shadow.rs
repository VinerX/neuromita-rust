//! Test-only relationship experiment. All facts belong to a fresh in-memory session.
#[path = "relationships_shadow/cases.rs"]
mod cases;
#[path = "relationships_shadow/legacy.rs"]
mod legacy;
#[path = "relationships_shadow/model.rs"]
pub mod model;

use std::collections::{BTreeMap, BTreeSet};

use neuromita::{
    character::CharacterId,
    timeline::{
        EventId,
        domain::{
            ActorId, ActorKey, BranchId, EventDraft, EventKind, KnownEvent, SessionId,
            TimelineError, TimelineStore, character_view,
        },
    },
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use legacy::Baseline;
use model::{HistoryEntry, RelationshipContext, RelationshipEffect, SubjectId};

const EFFECTS: &str = "shadow_relationship_effects";
const BASELINE: &str = "shadow_relationship_baseline";

#[derive(Clone)]
struct Proposal {
    branch: BranchId,
    id: EventId,
    owner: ActorKey,
    text: String,
    effects: Vec<RelationshipEffect>,
}

enum Decision {
    Accept,
    Cancel,
}

struct Shadow {
    store: TimelineStore,
    root: BranchId,
    actors: BTreeMap<ActorKey, CharacterId>,
}

impl Shadow {
    fn new() -> Self {
        let mut store = TimelineStore::new();
        let root = BranchId::new();
        store.create_session(SessionId::new(), root).unwrap();
        Self {
            store,
            root,
            actors: BTreeMap::new(),
        }
    }

    fn spawn(&mut self, template: CharacterId) -> ActorKey {
        let key = ActorKey::new(
            self.store.branch(self.root).unwrap().session_id,
            ActorId::new(),
        );
        self.actors.insert(key, template);
        key
    }

    fn template(&self, key: ActorKey) -> Result<CharacterId, TimelineError> {
        self.actors
            .get(&key)
            .copied()
            .ok_or(TimelineError::NotFound)
    }

    fn valid_subject(&self, owner: ActorKey, subject: SubjectId) -> bool {
        match subject {
            SubjectId::Player => true,
            SubjectId::Character(key) => key != owner && self.actors.contains_key(&key),
        }
    }

    fn address(&self, draft: &mut EventDraft, audience: &[ActorKey]) -> Result<(), TimelineError> {
        for key in audience {
            draft.observers.insert(self.template(*key)?);
        }
        draft
            .payload
            .insert("shadow_audience".into(), json!(audience));
        Ok(())
    }

    fn view(
        &self,
        branch: BranchId,
        owner: ActorKey,
        through: Option<u64>,
    ) -> Result<Vec<KnownEvent>, TimelineError> {
        let template = self.template(owner)?;
        let head = self.store.branch(branch)?.head_sequence;
        let bound = through.unwrap_or(head);
        if bound > head {
            return Err(TimelineError::Invalid("prefix exceeds branch head"));
        }
        let mut world = self.store.world(branch)?;
        world.retain(|fact| fact.sequence <= bound);
        // Narrow template witnesses on a detached prefix before applying knowledge controls.
        for fact in &mut world {
            let draft = &mut fact.draft;
            if let Some(kind) = draft.payload.remove("shadow_knowledge_control") {
                draft.kind = decode(&kind)?;
            }
            if draft.observers.contains(&template) {
                let audience = draft
                    .payload
                    .get("shadow_audience")
                    .ok_or(TimelineError::Invalid("missing audience"))?;
                if !decode::<Vec<ActorKey>>(audience)?.contains(&owner) {
                    draft.observers.remove(&template);
                }
            }
        }
        let mut known = character_view(&world, template);
        known.retain(|event| {
            event
                .fact
                .draft
                .payload
                .get("shadow_owner")
                .is_none_or(|key| key == &json!(owner))
        });
        Ok(known)
    }

    fn private_event(
        &self,
        kind: EventKind,
        id: EventId,
        owner: ActorKey,
    ) -> Result<EventDraft, TimelineError> {
        let mut draft = EventDraft::new(kind);
        draft.id = id;
        draft.actor = Some(self.template(owner)?.to_string());
        self.address(&mut draft, &[owner])?;
        draft.payload.insert("shadow_owner".into(), json!(owner));
        Ok(draft)
    }

    fn import(&mut self, id: EventId, baseline: &Baseline) -> Result<(), TimelineError> {
        let owner = baseline.owner();
        if !baseline.subjects().all(|id| self.valid_subject(owner, id)) {
            return Err(TimelineError::Invalid("unknown subject"));
        }
        let world = self.store.world(self.root)?;
        let head = world.last().map_or(0, |fact| fact.sequence);
        if !world.iter().any(|fact| fact.draft.id == id)
            && world.iter().any(|fact| {
                !fact.draft.payload.contains_key(BASELINE)
                    || fact.draft.payload.get("shadow_owner") == Some(&json!(owner))
            })
        {
            return Err(TimelineError::Conflict);
        }
        let mut note = self.private_event(EventKind::SessionNote, id, owner)?;
        note.payload.insert(BASELINE.into(), json!(baseline));
        self.store.append(
            self.root,
            head,
            &id.0.to_string(),
            json!({"import": owner}),
            vec![note],
        )?;
        Ok(())
    }

    fn decide(
        &mut self,
        branch: BranchId,
        expected_head: u64,
        proposal: &Proposal,
        decision: Decision,
    ) -> Result<(), TimelineError> {
        if matches!(decision, Decision::Cancel) {
            return Ok(());
        }
        if branch != proposal.branch {
            return Err(TimelineError::Conflict);
        }
        let owner = proposal.owner;
        let known = self.view(branch, owner, Some(expected_head))?;
        let visible: BTreeSet<_> = known.iter().map(|event| event.fact.draft.id).collect();
        if proposal.text.trim().is_empty()
            || proposal.effects.iter().any(|effect| {
                !self.valid_subject(owner, effect.subject)
                    || !visible.contains(&effect.cause)
                    || !effect.change.is_valid()
            })
        {
            return Err(TimelineError::Invalid("invalid relationship proposal"));
        }

        let mut reply = self.private_event(EventKind::CharacterMessage, proposal.id, owner)?;
        reply.payload.insert("content".into(), json!(proposal.text));
        reply
            .payload
            .insert(EFFECTS.into(), json!(proposal.effects));
        self.store.append(
            branch,
            expected_head,
            &proposal.id.0.to_string(),
            json!({"accepted_at": expected_head}),
            vec![reply],
        )?;
        Ok(())
    }

    fn context(
        &self,
        branch: BranchId,
        through: Option<u64>,
        owner: ActorKey,
    ) -> Result<RelationshipContext, TimelineError> {
        let mut known = self.view(branch, owner, through)?;
        let visible: BTreeSet<_> = known.iter().map(|event| event.fact.draft.id).collect();
        // Relearning an old reply restores its position in acceptance order.
        known.sort_by_key(|event| event.fact.sequence);
        let mut context = RelationshipContext::new(owner);
        for event in known {
            let draft = event.fact.draft;
            if draft.payload.get("shadow_owner") != Some(&json!(owner)) {
                continue;
            }
            if draft.kind == EventKind::SessionNote
                && let Some(value) = draft.payload.get(BASELINE)
            {
                decode::<Baseline>(value)?.project(&mut context);
            }
            if draft.kind == EventKind::CharacterMessage
                && let Some(value) = draft.payload.get(EFFECTS)
            {
                for effect in decode::<Vec<RelationshipEffect>>(value)? {
                    if visible.contains(&effect.cause) {
                        context.relation_mut(effect.subject).record(HistoryEntry {
                            reply: draft.id,
                            cause: effect.cause,
                            change: effect.change,
                        });
                    }
                }
            }
        }
        Ok(context)
    }
}

fn decode<T: DeserializeOwned>(value: &Value) -> Result<T, TimelineError> {
    serde_json::from_value(value.clone())
        .map_err(|_| TimelineError::Invalid("invalid shadow payload"))
}
