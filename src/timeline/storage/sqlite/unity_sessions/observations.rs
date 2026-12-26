use super::*;
use crate::timeline::session_command::ObservationBatch;

pub(super) fn publish(
    db: &Connection,
    batch: ObservationBatch,
) -> Result<(Value, bool), TimelineError> {
    // Both the first write and a receipt replay must still own the active Sandbox.
    guard_sandbox_write(db)?;
    let active = current_selection(db)?;
    let branch = branch_info(db, active.branch_id)?;
    if branch.id.0 != batch.expected_branch_id || branch.session_id.0 != batch.session_id {
        return Err(TimelineError::ConcurrentWrite);
    }

    let key = format!("unity:sandbox_observations:{}", batch.operation_id);
    let observer = batch.observer_character_id;
    let mut drafts = Vec::with_capacity(batch.events.len());
    for event in batch.events {
        let mut draft = EventDraft::new(EventKind::UnityEvent);
        draft.id = EventId(event.event_id);
        draft.occurred_at_unix_ms = event.occurred_at_unix_ms;
        draft.observers.insert(observer);
        draft
            .payload
            .insert("text".into(), Value::String(event.text));
        drafts.push(draft);
    }
    let ack = json!({
        "operation_id": id(batch.operation_id),
        "branch_id": id(branch.id.0),
        "session_id": id(branch.session_id.0),
        "observer_character_id": observer.as_str(),
        "event_ids": drafts.iter().map(|d| id(d.id.0)).collect::<Vec<_>>(),
    });
    // Receipt::matches normally ignores server-assigned timestamps. Here the
    // source time is part of the immutable client intent.
    let command = json!({
        "kind": "sandbox_observations",
        "source_times": drafts.iter().map(|d| d.occurred_at_unix_ms).collect::<Vec<_>>(),
    });
    if let Some(receipt) = append_receipt(db, branch.id, &key)? {
        return if receipt.matches(&command, &drafts) {
            Ok((ack, false))
        } else {
            Err(TimelineError::Conflict)
        };
    }
    let world = IndexedWorld::new(db, branch.id)?;
    let facts = TimelineStore::validate_batch(branch, branch.head_sequence, &drafts, &world)?;
    let receipt = Receipt::new(command, drafts, facts);
    save_indexed_append(db, branch.id, branch.head_sequence, &key, &receipt)?;
    Ok((ack, true))
}
