use super::{
    BranchId, CharacterId, Connection, SessionId, TimelineError, actor_wire, decode, id, invalid,
};
use crate::timeline::domain::{EventKind, TimelineFact};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) fn valid_actor(actor: &str) -> bool {
    !actor.is_empty()
        && actor != "Player"
        && actor == actor.trim()
        && actor.len() <= 192
        && !actor.chars().any(char::is_control)
}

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
        "SELECT a.actor_id,a.template_id,a.epoch,d.death_id,d.receipt_json
        FROM timeline_unity_hardcore_actors a JOIN timeline_unity_hardcore_actor_deaths d
        ON a.session_id=d.session_id LIMIT 0",
        &[],
    )?;
    Ok(())
}

/// A reset, its receipt and the actor epoch are committed together. Verify the
/// same invariant on reads, including after a restart. Only visit reset rows.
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
    let bindings = connection.query(
        "SELECT actor_id,template_id,epoch FROM timeline_unity_hardcore_actors WHERE session_id=?",
        &[&session_key],
    )?;
    let owners = super::super::read_actors(connection, session)?;
    if CharacterId::ALL.into_iter().any(|id| {
        !owners
            .iter()
            .any(|owner| owner.is_primary() && owner.template() == id)
    }) {
        return Err(inconsistent());
    }
    let mut actors = BTreeMap::new();
    for row in &bindings {
        let template = CharacterId::parse(&row[1]).ok_or_else(inconsistent)?;
        let epoch = super::super::parse_u64(&row[2])?;
        if !valid_actor(&row[0])
            || actors
                .insert(template, (row[0].as_str(), epoch, 0u64))
                .is_some()
        {
            return Err(inconsistent());
        }
    }
    // A missing binding is safe only before this template acquired any
    // history. A later bind must never inherit an orphaned private conversation.
    let orphan = connection.query(
        "SELECT 1 FROM timeline_actors owner
         WHERE owner.session_id=?1 AND owner.role='primary'
         AND NOT EXISTS(SELECT 1 FROM timeline_unity_hardcore_actors a
                        WHERE a.session_id=?1 AND a.template_id=owner.template)
         AND EXISTS(SELECT 1 FROM timeline_acquisitions k
                    WHERE k.branch_id=?2 AND k.character_id=owner.template) LIMIT 1",
        &[&session_key, &branch.0.to_string()],
    )?;
    if !orphan.is_empty() {
        return Err(inconsistent());
    }
    let count = connection.query(
        "SELECT COUNT(*) FROM timeline_unity_hardcore_actor_deaths WHERE session_id=?",
        &[&session_key],
    )?;
    let resets = connection.query(
        "SELECT r.character_id,COALESCE(e.fact_json,''),COALESCE(d.receipt_json,'')
         FROM timeline_resets r
         LEFT JOIN timeline_events e ON e.branch_id=r.branch_id AND e.sequence=r.sequence
         LEFT JOIN timeline_unity_hardcore_actor_deaths d ON d.session_id=?1
             AND d.death_id=json_extract(e.fact_json,'$.draft.payload.hardcore_death_id')
         WHERE r.branch_id=?2 ORDER BY r.sequence",
        &[&session_key, &branch.0.to_string()],
    )?;
    if super::super::parse_u64(&count[0][0])? != resets.len() as u64 {
        return Err(inconsistent());
    }
    for row in resets {
        let template = CharacterId::parse(&row[0]).ok_or_else(inconsistent)?;
        let (actor, _, seen) = actors.get_mut(&template).ok_or_else(inconsistent)?;
        let fact: TimelineFact = decode(&row[1])?;
        let receipt: Value = decode(&row[2])?;
        let death = fact
            .draft
            .payload
            .get("hardcore_death_id")
            .and_then(Value::as_str)
            .and_then(|value| uuid::Uuid::parse_str(value).ok())
            .ok_or_else(inconsistent)?;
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
    if actors.values().any(|(_, epoch, seen)| epoch != seen) {
        return Err(inconsistent());
    }
    Ok(())
}

/// The physical save cannot roll back a later world change. Private messages,
/// their effects and verified deaths live on the Timeline independently.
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
                if actor == Some(template.as_str()) => {}
            EventKind::CharacterContextReset if draft.payload.contains_key("hardcore_death_id") => {
            }
            EventKind::UnityEvent => {
                // In a batched react, only the last ID is the Unity request ID.
                let key = format!("semantic:unity:react:{}", draft.id.0);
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
