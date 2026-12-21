//! Recover historical response statistics in one bounded scan per affected branch.
use super::{
    SessionTimeline, character_projection,
    domain::{CausalRelation, EventKind, TimelineError, TimelineFact},
};
use crate::{character_state::CharacterBehavior, identity::CharacterId};
use std::collections::HashMap;

impl SessionTimeline {
    pub(crate) fn behaviors_after_replies(
        &self,
        targets: &[(CharacterId, &TimelineFact)],
    ) -> Result<Vec<CharacterBehavior>, TimelineError> {
        let mut branches = HashMap::new();
        for (index, (_, fact)) in targets.iter().enumerate() {
            branches
                .entry(fact.branch_id)
                .or_insert_with(Vec::new)
                .push(index);
        }
        let mut results = vec![CharacterBehavior::default(); targets.len()];
        for (branch, mut indices) in branches {
            indices.sort_unstable_by_key(|&i| targets[i].1.sequence);
            let mut pending = indices.into_iter().peekable();
            let mut states = HashMap::<CharacterId, CharacterBehavior>::new();
            let head = self.store.branch(branch)?.head_sequence;
            let mut after = 0;
            let mut active: Option<usize> = None;
            while after < head {
                let page = self.store.read(branch, after, Some(head), 256, None)?;
                if page.is_empty() {
                    return Err(TimelineError::Conflict);
                }
                for fact in page {
                    if fact.sequence <= after {
                        return Err(TimelineError::Conflict);
                    }
                    after = fact.sequence;
                    if let Some(i) = active
                        && !fact.draft.links.iter().any(|link| {
                            link.relation == CausalRelation::CausedBy
                                && link.event_id == targets[i].1.draft.id
                        })
                    {
                        active = None;
                        if pending.peek().is_none() {
                            break;
                        }
                    }
                    if pending
                        .peek()
                        .is_some_and(|&i| targets[i].1.sequence == after)
                    {
                        let i = pending.next().ok_or(TimelineError::Conflict)?;
                        let (actor, reply) = targets[i];
                        if fact.draft.id != reply.draft.id
                            || fact.draft.kind != EventKind::CharacterMessage
                            || fact.draft.actor.as_deref() != Some(actor.as_str())
                        {
                            return Err(TimelineError::Conflict);
                        }
                        active = Some(i);
                    }
                    match fact.draft.kind {
                        EventKind::CharacterStateChanged => {
                            if let Some(actor) =
                                fact.draft.actor.as_deref().and_then(CharacterId::parse)
                            {
                                states.insert(
                                    actor,
                                    character_projection::committed_behavior(&fact)?,
                                );
                            }
                        }
                        EventKind::CharacterContextReset => {
                            states.retain(|actor, _| {
                                !character_projection::resets_hardcore_actor(&fact, *actor)
                            });
                        }
                        _ => {}
                    }
                    if let Some(i) = active {
                        results[i] = states.get(&targets[i].0).copied().unwrap_or_default();
                    }
                }
                if active.is_none() && pending.peek().is_none() {
                    break;
                }
            }
            if pending.peek().is_some() {
                return Err(TimelineError::Conflict);
            }
        }
        Ok(results)
    }
}
