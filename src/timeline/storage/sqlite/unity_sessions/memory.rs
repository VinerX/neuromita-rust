use super::{
    BranchId, CharacterId, Connection, SessionId, TimelineError, actor_wire, decode, id, invalid,
};
use crate::timeline::domain::{EventKind, TimelineFact};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) use crate::timeline::session_command::valid_actor;

pub(super) fn death_receipt(
    session: SessionId,
    branch: BranchId,
    actor: &str,
    template: CharacterId,
    previous_epoch: u64,
    death_id: uuid::Uuid,
    reset: crate::identity::EventId,
) -> Result<(u64, Value), TimelineError> {
    let epoch = previous_epoch
        .checked_add(1)
        .filter(|epoch| *epoch <= i32::MAX as u64)
        .ok_or_else(|| invalid("Hardcore actor epoch exceeds Unity Int32"))?;
    let mut output = actor_wire(session, branch, actor, template, epoch);
    output["previous_epoch"] = json!(previous_epoch);
    output["death_id"] = json!(id(death_id));
    output["reset_event_id"] = json!(id(reset.0));
    Ok((epoch, output))
}

pub(super) fn check_storage(connection: &Connection) -> Result<(), TimelineError> {
    connection.query(
        "SELECT a.actor_id,a.template_id,a.epoch,a.private_head,d.death_id,d.receipt_json,p.first_sequence,p.receipt_json
        FROM timeline_unity_hardcore_actors a JOIN timeline_unity_hardcore_actor_deaths d
        ON a.session_id=d.session_id JOIN timeline_unity_actor_receipts p ON p.owner_id=a.owner_id LIMIT 0",
        &[],
    )?;
    Ok(())
}

/// A reset, its receipt and the actor epoch are committed together. Verify the
/// same invariant on reads, including after a restart and replay of private actor journals.
pub(super) fn validate(
    connection: &Connection,
    session: SessionId,
    branch: BranchId,
) -> Result<(), TimelineError> {
    let inconsistent = || invalid("inconsistent Hardcore actor memory");
    if super::branch_info(connection, branch)?.session_id != session {
        return Err(inconsistent());
    }
    let session_key = session.0.to_string();
    let bindings = super::instances::validated_bindings(connection, session)?;
    let mut actors = BTreeMap::new();
    let mut all_resets = Vec::new();
    for binding in &bindings {
        if binding.owner.is_primary() {
            if actors
                .insert(binding.owner.template(), binding.actor.as_str())
                .is_some()
            {
                return Err(inconsistent());
            }
        } else {
            let store = super::instances::load(connection, branch, binding)?;
            all_resets.extend(
                store
                    .world(branch)?
                    .into_iter()
                    .filter(|fact| fact.draft.kind == EventKind::CharacterContextReset)
                    .map(|fact| (binding.actor.as_str(), fact)),
            );
        }
    }
    // A missing binding is safe only before this template acquired any
    // history. A later bind must never inherit an orphaned private conversation.
    let orphan = connection.query(
        "SELECT 1 FROM timeline_actors owner
         WHERE owner.session_id=?1 AND owner.role='primary'
         AND NOT EXISTS(SELECT 1 FROM timeline_unity_hardcore_actors a
                        WHERE a.session_id=?1 AND a.owner_id=owner.actor_id)
         AND EXISTS(SELECT 1 FROM timeline_acquisitions k
                    WHERE k.branch_id=?2 AND k.character_id=owner.template) LIMIT 1",
        &[&session_key, &branch.0.to_string()],
    )?;
    if !orphan.is_empty() {
        return Err(inconsistent());
    }
    let deaths = connection.query(
        "SELECT death_id,receipt_json FROM timeline_unity_hardcore_actor_deaths WHERE session_id=?",
        &[&session_key],
    )?;
    let mut receipts = deaths
        .iter()
        .map(|row| (row[0].as_str(), row[1].as_str()))
        .collect::<BTreeMap<_, _>>();
    let resets = connection.query(
        "SELECT r.character_id,COALESCE(e.fact_json,''),r.sequence
         FROM timeline_resets r
         LEFT JOIN timeline_events e ON e.branch_id=r.branch_id AND e.sequence=r.sequence
         WHERE r.branch_id=? ORDER BY r.sequence",
        &[&branch.0.to_string()],
    )?;
    let mut observed = BTreeMap::new();
    for binding in &bindings {
        observed.insert(
            binding.actor.as_str(),
            (binding.owner.template(), binding.epoch, 0u64),
        );
    }
    for row in resets {
        let template = CharacterId::parse(&row[0]).ok_or_else(inconsistent)?;
        let actor = *actors.get(&template).ok_or_else(inconsistent)?;
        let fact: TimelineFact = decode(&row[1])?;
        if fact.sequence != super::super::parse_u64(&row[2])? {
            return Err(inconsistent());
        }
        all_resets.push((actor, fact));
    }
    for (actor, fact) in all_resets {
        let (template, _, seen) = observed.get_mut(actor).ok_or_else(inconsistent)?;
        let template = *template;
        let death = fact
            .draft
            .payload
            .get("hardcore_death_id")
            .and_then(Value::as_str)
            .and_then(|value| uuid::Uuid::parse_str(value).ok())
            .ok_or_else(inconsistent)?;
        let receipt: Value = decode(
            receipts
                .remove(id(death).as_str())
                .ok_or_else(inconsistent)?,
        )?;
        let (next, expected) = death_receipt(
            session,
            branch,
            actor,
            template,
            *seen,
            death,
            fact.draft.id,
        )?;
        if fact.session_id != session
            || fact.branch_id != branch
            || fact.draft.kind != EventKind::CharacterContextReset
            || fact.draft.observers.len() != 1
            || !fact.draft.observers.contains(&template)
            || receipt != expected
        {
            return Err(inconsistent());
        }
        *seen = next;
    }
    if !receipts.is_empty() || observed.values().any(|(_, epoch, seen)| epoch != seen) {
        return Err(inconsistent());
    }
    Ok(())
}

pub(super) fn reaction_key(event: super::EventId) -> String {
    format!("semantic:unity:react:{}", event.0)
}

/// The physical save cannot roll back a later world change. Private messages,
/// their effects, primary reminders and verified deaths live independently on the Timeline.
pub(super) fn validate_resume(
    connection: &Connection,
    checkpoint: &super::Checkpoint,
) -> Result<(), TimelineError> {
    let branch = checkpoint.branch;
    let tail = super::read_page(
        connection,
        branch,
        checkpoint.sequence,
        None,
        i64::MAX as usize,
        None,
    )?;
    let mut pending = tail.as_slice();
    let conflict = || invalid("unverified progress after Ironman checkpoint");
    while let Some(last) = pending.last() {
        let draft = &last.draft;
        let template = draft
            .observers
            .iter()
            .next()
            .copied()
            .ok_or_else(conflict)?;
        if draft.observers.len() != 1 || last.branch_id != branch {
            return Err(conflict());
        }
        let actor = draft.actor.as_deref();
        match draft.kind {
            EventKind::PlayerMessage if actor == Some("player") => {}
            EventKind::CharacterMessage
            | EventKind::CharacterObservation
            | EventKind::CharacterStateChanged
            | EventKind::CharacterVariablesChanged
            | EventKind::CharacterMemoryChanged
            | EventKind::CharacterWorkingStateReplaced
            | EventKind::ReminderScheduled
            | EventKind::ReminderUpdated
            | EventKind::ReminderDeleted
            | EventKind::ReminderFired
            | EventKind::ReminderDeliveryFailed
            | EventKind::ReminderDeliverySettled
            | EventKind::ReminderDeliveryRetried
            | EventKind::ReminderToolResult
                if actor == Some(template.as_str()) => {}
            EventKind::CharacterContextReset if draft.payload.contains_key("hardcore_death_id") => {
            }
            EventKind::UnityEvent => {
                // In a batched react, only the last ID is the Unity request ID.
                let key = reaction_key(draft.id);
                let receipt =
                    super::append_receipt(connection, branch, &key)?.ok_or_else(conflict)?;
                let batch = receipt.result();
                let start = pending
                    .len()
                    .checked_sub(batch.len())
                    .ok_or_else(conflict)?;
                if batch.is_empty()
                    || batch != &pending[start..]
                    || batch.iter().any(|item| {
                        let event = &item.draft;
                        event.kind != EventKind::UnityEvent
                            || event.actor.is_some()
                            || event.observers != draft.observers
                            || !event.links.is_empty()
                            || event.payload.len() != 1
                            || !event.payload.get("text").is_some_and(Value::is_string)
                    })
                {
                    return Err(conflict());
                }
                pending = &pending[..start];
                continue;
            }
            _ => return Err(conflict()),
        }
        pending = &pending[..pending.len() - 1];
    }
    Ok(())
}
