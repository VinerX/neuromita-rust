use crate::{
    character_state::{
        CharacterBehavior, CharacterState, CharacterStateDelta, CharacterWorkingState,
    },
    identity::{CharacterId, EventId},
    memory::{CharacterMemories, MemoryChange},
    timeline::domain::{self, CausalRelation, EventKind, TimelineError, TimelineFact},
};

pub(super) fn resets_hardcore_actor(fact: &TimelineFact, character: CharacterId) -> bool {
    fact.draft.kind == EventKind::CharacterContextReset
        && fact.draft.observers.contains(&character)
        && fact.draft.payload.contains_key("hardcore_death_id")
}

pub(crate) fn character_state(
    facts: &[TimelineFact],
    character: CharacterId,
) -> Result<CharacterState, TimelineError> {
    let count = domain::accepted_reply_count(facts, character)?;
    character_state_with_reply_count(facts, character, count)
}

pub(crate) fn character_state_with_reply_count(
    facts: &[TimelineFact],
    character: CharacterId,
    count: u64,
) -> Result<CharacterState, TimelineError> {
    Ok(CharacterState::from_behavior(
        character_behavior_at(facts, character)?,
        count,
    ))
}

pub(crate) fn character_behavior_at(
    facts: &[TimelineFact],
    character: CharacterId,
) -> Result<CharacterBehavior, TimelineError> {
    fold_character_behavior(facts, character, |_, _, _| {})
}

/// Historical deltas keyed by effect identity, before observer visibility is applied.
pub(crate) type AcceptedStateChanges = std::collections::BTreeMap<EventId, CharacterStateDelta>;

pub(crate) fn character_state_projection(
    facts: &[TimelineFact],
    character: CharacterId,
    count: u64,
) -> Result<(CharacterState, AcceptedStateChanges), TimelineError> {
    let mut changes = AcceptedStateChanges::new();
    let behavior = fold_character_behavior(facts, character, |fact, before, after| {
        let mut causes = fact
            .draft
            .links
            .iter()
            .filter(|link| link.relation == CausalRelation::CausedBy);
        if causes.next().is_some() && causes.next().is_none() {
            changes.insert(fact.draft.id, behavior_delta(before, after));
        }
    })?;
    Ok((CharacterState::from_behavior(behavior, count), changes))
}

fn fold_character_behavior(
    facts: &[TimelineFact],
    character: CharacterId,
    observe: impl FnMut(&TimelineFact, CharacterBehavior, CharacterBehavior),
) -> Result<CharacterBehavior, TimelineError> {
    fold_character_behavior_from(CharacterBehavior::default(), facts, character, observe)
}

fn fold_character_behavior_from(
    mut current: CharacterBehavior,
    facts: &[TimelineFact],
    character: CharacterId,
    mut observe: impl FnMut(&TimelineFact, CharacterBehavior, CharacterBehavior),
) -> Result<CharacterBehavior, TimelineError> {
    for fact in facts.iter() {
        if resets_hardcore_actor(fact, character) {
            current = CharacterBehavior::default();
        }
        if fact.draft.kind != EventKind::CharacterStateChanged
            || fact
                .draft
                .actor
                .as_deref()
                .and_then(crate::identity::CharacterId::parse)
                != Some(character)
        {
            continue;
        }
        let next = committed_behavior(fact)?;
        observe(fact, current, next);
        current = next;
    }
    Ok(current)
}

pub(crate) fn committed_behavior(fact: &TimelineFact) -> Result<CharacterBehavior, TimelineError> {
    let next: CharacterBehavior = serde_json::from_value(
        fact.draft
            .payload
            .get("state")
            .cloned()
            .ok_or(TimelineError::Invalid("state change has no state"))?,
    )
    .map_err(|_| TimelineError::Invalid("invalid state change"))?;
    if !next.is_valid() {
        return Err(TimelineError::Invalid("invalid accepted character state"));
    }
    Ok(next)
}

pub(crate) fn behavior_delta(
    before: CharacterBehavior,
    after: CharacterBehavior,
) -> CharacterStateDelta {
    CharacterStateDelta {
        attitude: after.attitude - before.attitude,
        boredom: after.boredom - before.boredom,
        stress: after.stress - before.stress,
    }
}

/// Advance the same canonical state projection from a certified committed
/// prefix. The accepted reply count is independent of subjective knowledge.
#[cfg(feature = "sqlite-system")]
pub(crate) fn advance_character_state(
    prior: Option<&CharacterState>,
    facts: &[TimelineFact],
    character: CharacterId,
    appended_replies: u64,
) -> Result<CharacterState, TimelineError> {
    let behavior = prior
        .map(|state| CharacterBehavior {
            attitude: state.attitude,
            boredom: state.boredom,
            stress: state.stress,
        })
        .unwrap_or_default();
    let count = prior
        .map_or(0, |state| state.accepted_replies)
        .checked_add(appended_replies)
        .ok_or(TimelineError::Invalid("reply count overflow"))?;
    Ok(CharacterState::from_behavior(
        fold_character_behavior_from(behavior, facts, character, |_, _, _| {})?,
        count,
    ))
}

pub(crate) fn character_working_state_at(
    facts: &[TimelineFact],
    character: CharacterId,
) -> Result<CharacterWorkingState, TimelineError> {
    let mut current = CharacterWorkingState::default();
    for fact in facts.iter() {
        if fact.draft.kind == EventKind::CharacterContextReset
            && fact.draft.observers.contains(&character)
        {
            current = CharacterWorkingState::default();
        }
        if fact.draft.kind != EventKind::CharacterWorkingStateReplaced
            || fact
                .draft
                .actor
                .as_deref()
                .and_then(crate::identity::CharacterId::parse)
                != Some(character)
        {
            continue;
        }
        let next: CharacterWorkingState =
            serde_json::from_value(fact.draft.payload.get("working_state").cloned().ok_or(
                TimelineError::Invalid("working state effect has no payload"),
            )?)
            .map_err(|_| TimelineError::Invalid("invalid accepted working state"))?;
        if !next.is_valid() {
            return Err(TimelineError::Invalid("invalid accepted working state"));
        }
        current = next;
    }
    Ok(current)
}

/// Revision of this character's memory stream, independent of unrelated Timeline events.
/// The last committed event identity prevents an A -> B -> A edit from accepting
/// a stale snapshot whose visible records happen to match again.
pub(crate) fn character_memory_revision_at(
    facts: &[TimelineFact],
    character: CharacterId,
) -> Option<crate::identity::EventId> {
    facts.iter().rev().find_map(|fact| {
        (resets_hardcore_actor(fact, character)
            || (fact.draft.kind == EventKind::CharacterMemoryChanged
                && fact.draft.actor.as_deref().and_then(CharacterId::parse) == Some(character)))
        .then_some(fact.draft.id)
    })
}

pub(crate) fn character_memories_at(
    facts: &[TimelineFact],
    character: CharacterId,
) -> Result<CharacterMemories, TimelineError> {
    let mut book = CharacterMemories::default();
    extend_memories(&mut book, facts, character)?;
    Ok(book)
}

pub(super) fn extend_memories(
    book: &mut CharacterMemories,
    facts: &[TimelineFact],
    character: CharacterId,
) -> Result<(), TimelineError> {
    for fact in facts {
        if resets_hardcore_actor(fact, character) {
            *book = CharacterMemories::default();
        }
        // A successful reply owns its retrieval evidence on this branch. Other
        // observers of the dialogue must never inherit the speaker's accesses.
        if fact.draft.kind == EventKind::CharacterMessage
            && fact.draft.actor.as_deref().and_then(CharacterId::parse) == Some(character)
            && let Some(value) = fact.draft.payload.get("retrieved_facts")
        {
            let ids: Vec<crate::memory::MemoryId> = serde_json::from_value(value.clone())
                .map_err(|_| TimelineError::Invalid("invalid reply memory retrieval"))?;
            for id in ids {
                book.mark_retrieved(id);
            }
        }
        if fact.draft.kind != EventKind::CharacterMemoryChanged
            || fact
                .draft
                .actor
                .as_deref()
                .and_then(crate::identity::CharacterId::parse)
                != Some(character)
        {
            continue;
        }
        let change: MemoryChange = serde_json::from_value(
            fact.draft
                .payload
                .get("change")
                .cloned()
                .ok_or(TimelineError::Invalid("missing memory change"))?,
        )
        .map_err(|_| TimelineError::Invalid("invalid committed memory change"))?;
        book.apply_committed_at(&change, Some(fact.draft.occurred_at_unix_ms))
            .map_err(TimelineError::Invalid)?;
    }
    Ok(())
}

pub(crate) fn validate_character_variables(
    vars: &std::collections::BTreeMap<String, serde_json::Value>,
) -> Result<(), &'static str> {
    if vars.is_empty() || vars.len() > 64 {
        return Err("invalid character variables count");
    }
    for (name, value) in vars {
        if name.len() > 80
            || !name.starts_with(|ch: char| ch.is_ascii_alphabetic() || ch == '_')
            || !name
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
            || matches!(
                name.as_str(),
                "CHARACTER_ID"
                    | "CURRENT_INPUT"
                    | "ACCEPTED_REPLIES"
                    | "attitude"
                    | "boredom"
                    | "stress"
            )
            || serde_json::to_vec(value).map_or(true, |data| data.len() > 4096)
        {
            return Err("invalid character variable value or name");
        }
    }
    Ok(())
}

pub(crate) fn character_variables_at(
    facts: &[TimelineFact],
    character: CharacterId,
) -> Result<std::collections::BTreeMap<String, serde_json::Value>, TimelineError> {
    let mut values = std::collections::BTreeMap::new();
    for fact in facts {
        if resets_hardcore_actor(fact, character) {
            values.clear();
        }
        if fact.draft.kind != EventKind::CharacterVariablesChanged
            || fact.draft.actor.as_deref().and_then(CharacterId::parse) != Some(character)
        {
            continue;
        }
        let changed: std::collections::BTreeMap<String, serde_json::Value> =
            serde_json::from_value(
                fact.draft
                    .payload
                    .get("variables")
                    .cloned()
                    .ok_or(TimelineError::Invalid("missing character variables"))?,
            )
            .map_err(|_| TimelineError::Invalid("invalid character variables"))?;
        validate_character_variables(&changed).map_err(TimelineError::Invalid)?;
        values.extend(changed);
    }
    Ok(values)
}

#[cfg(test)]
mod accepted_state_projection_tests {
    use super::*;
    use crate::timeline::domain::{BranchId, CausalLink, EventDraft, SessionId};

    #[test]
    fn accepted_changes_are_relative_to_previous_absolute_state_and_causal_reply() {
        let session = SessionId::new();
        let branch = BranchId::new();
        let first = EventId::new();
        let second = EventId::new();
        let other = EventId::new();
        let change =
            |sequence, who: CharacterId, attitude, boredom, stress, cause: Option<EventId>| {
                let mut draft = EventDraft::new(EventKind::CharacterStateChanged);
                draft.actor = Some(who.to_string());
                if let Some(event_id) = cause {
                    draft.links.push(CausalLink {
                        relation: CausalRelation::CausedBy,
                        event_id,
                    });
                }
                draft.payload.insert(
                    "state".into(),
                    serde_json::to_value(CharacterBehavior {
                        attitude,
                        boredom,
                        stress,
                    })
                    .unwrap(),
                );
                TimelineFact {
                    session_id: session,
                    branch_id: branch,
                    sequence,
                    draft,
                }
            };
        let facts = vec![
            change(1, CharacterId::Crazy, 66.0, 4.0, 5.0, Some(first)),
            change(2, CharacterId::Kind, 0.0, 0.0, 0.0, Some(other)),
            change(3, CharacterId::Crazy, 90.0, 2.0, 3.0, None),
            change(4, CharacterId::Crazy, 96.0, 0.0, 4.0, Some(second)),
            change(5, CharacterId::Crazy, 100.0, 0.0, 4.0, Some(second)),
        ];
        let (state, deltas) = character_state_projection(&facts, CharacterId::Crazy, 2).unwrap();
        assert_eq!(
            state,
            character_state_with_reply_count(&facts, CharacterId::Crazy, 2).unwrap()
        );
        assert_eq!(deltas.len(), 3);
        assert_eq!(
            deltas[&facts[0].draft.id],
            CharacterStateDelta {
                attitude: 6.0,
                boredom: -6.0,
                stress: 0.0
            }
        );
        assert_eq!(
            deltas[&facts[3].draft.id],
            CharacterStateDelta {
                attitude: 6.0,
                boredom: -2.0,
                stress: 1.0
            }
        );
        assert_eq!(
            deltas[&facts[4].draft.id],
            CharacterStateDelta {
                attitude: 4.0,
                boredom: 0.0,
                stress: 0.0
            }
        );
        assert!(!deltas.contains_key(&facts[1].draft.id));
        assert!(!deltas.contains_key(&facts[2].draft.id));
    }
}
