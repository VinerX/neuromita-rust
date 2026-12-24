//! Durable joint Unity transitions. Unity owns its world snapshot bytes;
//! the Timeline owns its snapshot descriptor, branch and decision receipt.
mod cartridges;
mod inspection;
pub(super) mod instances;
mod memory;
mod python;

use super::{
    BranchId, Connection, EventDraft, EventId, EventKind, IndexedWorld, Receipt, SessionId,
    SqliteTimelineRepository, TimelineError, TimelineSelection, TimelineStore, Uuid,
    advance_revision, branch_info, decode, encode, read_page, read_selection, revision,
    save_branch, save_indexed_append, save_session_root, select_branch_in_transaction,
};
use crate::identity::{CharacterId, HardcoreTurnScope};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(in crate::timeline) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS timeline_unity_transitions(
    operation_id TEXT PRIMARY KEY,
    pending INTEGER NOT NULL CHECK(pending IN (0,1)),
    receipt_json TEXT NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS timeline_one_pending_unity_transition
    ON timeline_unity_transitions(pending) WHERE pending=1;
CREATE TABLE IF NOT EXISTS timeline_unity_names(
    identity TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS timeline_unity_legacy_saves(
    save_id TEXT PRIMARY KEY,
    branch_id TEXT NOT NULL REFERENCES timeline_branches(branch_id)
);
CREATE TABLE IF NOT EXISTS timeline_unity_cartridges(
    branch_id TEXT NOT NULL REFERENCES timeline_branches(branch_id) ON DELETE CASCADE,
    checkpoint_id TEXT NOT NULL,
    character_id TEXT NOT NULL,
    lines_json TEXT NOT NULL,
    PRIMARY KEY(branch_id, checkpoint_id, character_id)
);
CREATE TABLE IF NOT EXISTS timeline_unity_player_tasks(
    request_id TEXT PRIMARY KEY,
    branch_id TEXT NOT NULL REFERENCES timeline_branches(branch_id),
    character_id TEXT NOT NULL,
    epoch TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    terminal_json TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS timeline_unity_retry_attempts(
    request_id TEXT PRIMARY KEY REFERENCES timeline_unity_player_tasks(request_id) ON DELETE CASCADE,
    attempt_id TEXT NOT NULL UNIQUE
);
CREATE TABLE IF NOT EXISTS timeline_unity_hardcore_runs(
    session_id TEXT PRIMARY KEY,
    branch_id TEXT NOT NULL UNIQUE REFERENCES timeline_branches(branch_id),
    ended_event_id TEXT UNIQUE,
    singleton INTEGER NOT NULL DEFAULT 1 CHECK(singleton=1)
);
CREATE UNIQUE INDEX IF NOT EXISTS timeline_one_open_hardcore_run
    ON timeline_unity_hardcore_runs(singleton) WHERE ended_event_id IS NULL;
CREATE TABLE IF NOT EXISTS timeline_unity_hardcore_actor_deaths(
    session_id TEXT NOT NULL REFERENCES timeline_unity_hardcore_runs(session_id),
    death_id TEXT NOT NULL,
    receipt_json TEXT NOT NULL,
    PRIMARY KEY(session_id,death_id)
);
";

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    snapshot_id: Uuid,
    sha256: String,
    version: u8,
    scene: String,
}
impl Snapshot {
    fn validate(&self) -> Result<(), TimelineError> {
        if self.version != 1
            || self.sha256.len() != 64
            || !self
                .sha256
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
            || self.scene.trim().is_empty()
            || self.scene.chars().count() > 240
        {
            return Err(TimelineError::Invalid("invalid Unity snapshot descriptor"));
        }
        Ok(())
    }

    fn wire(&self) -> Value {
        json!({
            "version": self.version, "snapshot_id": id(self.snapshot_id), "sha256": self.sha256, "scene": self.scene,
        })
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Checkpoint {
    event: EventId,
    branch: BranchId,
    sequence: u64,
    label: String,
    snapshot: Snapshot,
}
impl Checkpoint {
    fn wire(&self) -> Value {
        json!({
            "checkpoint_id": id(self.event.0), "branch_id": id(self.branch.0),
            "sequence": self.sequence, "label": self.label, "snapshot": self.snapshot.wire(),
        })
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Checkpoint,
    Fork,
    Resume,
    SelectBranch,
    NewSession,
    HardcoreNew,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum State {
    Prepared,
    Committed,
    Complete,
    Aborted,
}
impl State {
    fn pending(self) -> bool {
        matches!(self, Self::Prepared | Self::Committed)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Operation {
    operation_id: Uuid,
    intent: Value,
    kind: Kind,
    state: State,
    source: Checkpoint,
    target: Checkpoint,
    target_branch: BranchId,
    target_session: Uuid,
    staged_generation: u64,
    source_head: u64,
    target_head: u64,
}
fn append_receipt(
    connection: &Connection,
    branch: BranchId,
    key: &str,
) -> Result<Option<Receipt>, TimelineError> {
    let rows = connection.query(
        "SELECT receipt_json FROM timeline_receipts WHERE branch_id=? AND operation_key=?",
        &[&branch.0.to_string(), key],
    )?;
    rows.first().map(|row| decode(&row[0])).transpose()
}

impl Operation {
    fn confirms(
        &self,
        connection: &Connection,
        checkpoint: &Checkpoint,
    ) -> Result<bool, TimelineError> {
        if self.kind != Kind::Fork {
            return Ok(self.target.event == checkpoint.event);
        }
        // Unity retains the parent checkpoint in the fork response. The child
        // checkpoint is identified by the canonical append receipt instead.
        let key = format!("unity:target:{}", self.operation_id);
        let receipt = append_receipt(connection, self.target_branch, &key)?;
        Ok(receipt
            .as_ref()
            .and_then(|r| r.result().last())
            .is_some_and(|fact| fact.draft.id == checkpoint.event))
    }

    fn wire(&self) -> Value {
        let mut value = json!({
            "operation_id": id(self.operation_id), "kind": self.kind, "state": self.state,
            "source_branch_id": id(self.source.branch.0), "source_snapshot": self.source.snapshot.wire(),
            "target_branch_id": id(self.target_branch.0), "target_session_id": id(self.target_session),
            "source": self.source.wire(), "target": self.target.wire(),
            "reconnect": self.intent["command"] == "reconnect",
        });
        if self.intent["source_kind"].is_string() {
            value["source_kind"] = self.intent["source_kind"].clone();
        }
        if self.kind == Kind::SelectBranch {
            value["selection_style"] = json!("existing_branch");
            value["unity_world"] = json!("preserve");
        }
        value
    }
}

#[derive(Deserialize)]
struct Prepare {
    kind: Kind,
    expected_branch_id: Uuid,
    snapshot: Snapshot,
    #[serde(default)]
    target_branch_id: Option<Uuid>,
    #[serde(default)]
    expected_target_session_id: Option<Uuid>,
    #[serde(default)]
    checkpoint_id: Option<Uuid>,
    #[serde(default)]
    source_kind: Option<String>,
    #[serde(default)]
    expected_source_session_id: Option<Uuid>,
    #[serde(default)]
    source_operation_id: Option<Uuid>,
    #[serde(default)]
    initial_world: Option<Snapshot>,
    #[serde(default)]
    legacy_save_id: Option<String>,
    #[serde(default)]
    runtime_events: BTreeMap<CharacterId, Vec<String>>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    name: Option<String>,
}

fn invalid(reason: &'static str) -> TimelineError {
    TimelineError::Invalid(reason)
}

fn id(uuid: Uuid) -> String {
    uuid.simple().to_string()
}

fn input_id(intent: &Value, field: &str) -> Result<Uuid, TimelineError> {
    intent
        .get(field)
        .and_then(Value::as_str)
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or_else(|| invalid("invalid Unity operation identity"))
}

fn current_selection(connection: &Connection) -> Result<TimelineSelection, TimelineError> {
    read_selection(connection)?.ok_or(TimelineError::NotFound)
}

fn pending(connection: &Connection) -> Result<Option<Operation>, TimelineError> {
    let rows = connection.query(
        "SELECT receipt_json FROM timeline_unity_transitions WHERE pending=1",
        &[],
    )?;
    rows.first().map(|row| decode(&row[0])).transpose()
}

fn find_operation(
    connection: &Connection,
    operation_id: Uuid,
) -> Result<Option<Operation>, TimelineError> {
    let rows = connection.query(
        "SELECT receipt_json FROM timeline_unity_transitions WHERE operation_id=?",
        &[&id(operation_id)],
    )?;
    rows.first().map(|row| decode(&row[0])).transpose()
}

fn save_operation(connection: &Connection, operation: &Operation) -> Result<(), TimelineError> {
    connection.write(
        "INSERT INTO timeline_unity_transitions(operation_id,pending,receipt_json) VALUES(?,?,?)
         ON CONFLICT(operation_id) DO UPDATE SET pending=excluded.pending,receipt_json=excluded.receipt_json",
        &[&id(operation.operation_id), if operation.state.pending() { "1" } else { "0" }, &encode(operation)?],
    )
}

pub(super) fn ensure_ready(connection: &Connection) -> Result<(), TimelineError> {
    let rows = connection.query(
        "SELECT 1 FROM timeline_unity_transitions WHERE pending=1",
        &[],
    )?;
    if rows.is_empty() {
        Ok(())
    } else {
        Err(invalid("Unity session transition requires reconciliation"))
    }
}

pub(super) fn guard_sandbox_write(connection: &Connection) -> Result<(), TimelineError> {
    guard_gameplay(connection)?;
    let active = branch_info(connection, current_selection(connection)?.branch_id)?;
    if hardcore_run(connection, active.session_id)?.is_some() {
        return Err(invalid(
            "Hardcore history is read-only outside exact gameplay",
        ));
    }
    Ok(())
}

pub(super) fn guard_gameplay(connection: &Connection) -> Result<(), TimelineError> {
    ensure_ready(connection)?;
    let selection = current_selection(connection)?;
    let branch = branch_info(connection, selection.branch_id)?;
    if let Some(run) = hardcore_run(connection, branch.session_id)? {
        if run.ended.is_some() || run.branch != branch.id {
            return Err(invalid(
                "the Ironman run has ended or the branch does not match",
            ));
        }
        memory::validate(connection, branch.session_id, branch.id)?;
    }
    Ok(())
}

#[derive(Debug)]
struct HardcoreRun {
    branch: BranchId,
    ended: Option<String>,
}

fn hardcore_run(
    connection: &Connection,
    session: SessionId,
) -> Result<Option<HardcoreRun>, TimelineError> {
    let rows = connection.query(
        "SELECT branch_id,COALESCE(ended_event_id,'') FROM timeline_unity_hardcore_runs WHERE session_id=?",
        &[&session.0.to_string()],
    )?;
    rows.first()
        .map(|row| {
            Ok(HardcoreRun {
                branch: BranchId(super::parse_uuid(&row[0])?),
                ended: (!row[1].is_empty()).then(|| row[1].clone()),
            })
        })
        .transpose()
}

fn exact_run(
    connection: &Connection,
    session: SessionId,
    branch: BranchId,
) -> Result<(), TimelineError> {
    guard_gameplay(connection)?;
    let selection = current_selection(connection)?;
    if selection.branch_id != branch
        || hardcore_run(connection, session)?.is_none_or(|run| run.branch != branch)
    {
        return Err(TimelineError::Conflict);
    }
    Ok(())
}

fn actor_wire(
    session: SessionId,
    branch: BranchId,
    actor: &str,
    template: CharacterId,
    epoch: u64,
) -> Value {
    json!({
        "session_id": id(session.0), "branch_id": id(branch.0),
        "actor_id": actor, "template_id": template, "epoch": epoch,
    })
}

fn actor_scope(
    connection: &Connection,
    intent: &Value,
    death: bool,
) -> Result<(Value, bool), TimelineError> {
    let session = SessionId(input_id(intent, "session_id")?);
    let branch = BranchId(input_id(intent, "expected_branch_id")?);
    let actor = intent["actor_id"]
        .as_str()
        .filter(|actor| memory::valid_actor(actor))
        .ok_or_else(|| invalid("invalid Unity actor identity"))?;
    let template = intent["template_id"]
        .as_str()
        .and_then(CharacterId::parse)
        .ok_or_else(|| invalid("invalid Unity actor template"))?;
    let death_id = if death {
        Some(input_id(intent, "operation_id")?)
    } else {
        None
    };
    if let Some(death_id) = death_id {
        let rows = connection.query(
            "SELECT receipt_json FROM timeline_unity_hardcore_actor_deaths WHERE session_id=? AND death_id=?",
            &[&session.0.to_string(), &id(death_id)],
        )?;
        if let Some(row) = rows.first() {
            let receipt: Value = decode(&row[0])?;
            let run = hardcore_run(connection, session)?.ok_or(TimelineError::NotFound)?;
            memory::validate(connection, session, run.branch)?;
            return if receipt["actor_id"] == actor
                && receipt["branch_id"] == id(branch.0)
                && receipt["template_id"] == template.as_str()
            {
                Ok((receipt, false))
            } else {
                Err(TimelineError::Conflict)
            };
        }
    }
    exact_run(connection, session, branch)?;
    let (binding, inserted) = instances::bind(connection, session, actor, template)?;
    let epoch = binding.epoch;
    let Some(death_id) = death_id else {
        return Ok((
            actor_wire(session, branch, actor, template, epoch),
            inserted,
        ));
    };
    let mut draft = EventDraft::new(EventKind::CharacterContextReset);
    draft.observers.insert(template);
    draft
        .payload
        .insert("hardcore_death_id".into(), json!(id(death_id)));
    let (next, output) =
        memory::death_receipt(session, branch, actor, template, epoch, death_id, draft.id)?;
    let key = format!("unity:death:{death_id}");
    let command = json!({"type":"hardcore_actor_death", "actor_id":actor});
    if binding.owner.is_primary() {
        let previous = branch_info(connection, branch)?;
        let world = IndexedWorld::new(connection, branch)?;
        let facts = TimelineStore::validate_batch(
            previous,
            previous.head_sequence,
            &[draft.clone()],
            &world,
        )?;
        let receipt = Receipt::new(command, vec![draft], facts);
        save_indexed_append(connection, branch, previous.head_sequence, &key, &receipt)?;
    } else {
        instances::reset(connection, branch, &binding, &key, draft)?;
    }
    connection.write(
        "UPDATE timeline_unity_hardcore_actors SET epoch=? WHERE session_id=? AND actor_id=?",
        &[&next.to_string(), &session.0.to_string(), actor],
    )?;
    connection.write(
        "INSERT INTO timeline_unity_hardcore_actor_deaths(session_id,death_id,receipt_json) VALUES(?,?,?)",
        &[&session.0.to_string(), &id(death_id), &encode(&output)?],
    )?;
    Ok((output, true))
}

fn end_hardcore(
    connection: &Connection,
    intent: &Value,
    reset: bool,
) -> Result<(Value, bool), TimelineError> {
    let session = SessionId(input_id(intent, "session_id")?);
    let branch = BranchId(input_id(intent, "expected_branch_id")?);
    let operation = intent["operation_id"]
        .as_str()
        .ok_or_else(|| invalid("invalid Ironman end identity"))?;
    let suffix = if reset {
        operation.strip_prefix("hardcore-reset-")
    } else {
        Some(operation)
    };
    if suffix.is_none_or(|value| Uuid::parse_str(value).is_err()) {
        return Err(invalid("invalid Ironman end identity"));
    }
    let run = hardcore_run(connection, session)?.ok_or(TimelineError::NotFound)?;
    if run.branch != branch {
        return Err(TimelineError::Conflict);
    }
    let response =
        json!({"session_id":id(session.0),"branch_id":id(branch.0),"ended_event_id":operation});
    if let Some(ended) = run.ended {
        return if ended == operation {
            Ok((response, false))
        } else {
            Err(TimelineError::Conflict)
        };
    }
    ensure_ready(connection)?;
    connection.write(
        "UPDATE timeline_unity_hardcore_runs SET ended_event_id=? WHERE session_id=? AND ended_event_id IS NULL",
        &[operation, &session.0.to_string()],
    )?;
    let selection = current_selection(connection)?;
    if selection.branch_id == branch {
        select_branch_in_transaction(connection, branch, Some(selection))?;
    }
    Ok((response, true))
}

fn checkpoint_records(
    connection: &Connection,
    branch: BranchId,
) -> Result<Vec<Checkpoint>, TimelineError> {
    let rows = connection.query(
        "SELECT fact_json FROM timeline_events WHERE branch_id=? AND json_extract(fact_json, '$.draft.payload.snapshot_owner')='unity' ORDER BY sequence DESC",
        &[&branch.0.to_string()],
    )?;
    rows.into_iter()
        .map(|row| {
            let fact: super::TimelineFact = decode(&row[0])?;
            if fact.branch_id != branch || fact.draft.kind != EventKind::Checkpoint {
                return Err(invalid("invalid joint checkpoint record"));
            }
            let snapshot: Snapshot = decode(&fact.draft.payload["snapshot"].to_string())?;
            snapshot.validate()?;
            let label = fact.draft.payload["label"]
                .as_str()
                .ok_or_else(|| invalid("invalid joint checkpoint label"))?;
            Ok(Checkpoint {
                event: fact.draft.id,
                branch,
                sequence: fact.sequence,
                label: label.to_owned(),
                snapshot,
            })
        })
        .collect()
}

fn write_checkpoint(
    connection: &Connection,
    branch: BranchId,
    name: String,
    snapshot: Snapshot,
    events: BTreeMap<CharacterId, Vec<String>>,
    key: &str,
) -> Result<Checkpoint, TimelineError> {
    let previous = branch_info(connection, branch)?;
    let mut drafts = Vec::new();
    if events.len() > CharacterId::ALL.len()
        || events.values().any(|messages| {
            messages.len() > 30 || messages.iter().any(|text| text.chars().count() > 600)
        })
    {
        return Err(invalid("invalid buffered Unity events"));
    }
    for (character, messages) in events {
        for text in messages {
            let mut draft = EventDraft::new(EventKind::UnityEvent);
            draft.observers.insert(character);
            draft.payload.insert("text".into(), json!(text));
            drafts.push(draft);
        }
    }
    let mut draft = EventDraft::new(EventKind::Checkpoint);
    draft.payload.insert("snapshot".into(), json!(snapshot));
    draft
        .payload
        .insert("snapshot_owner".into(), json!("unity"));
    draft.payload.insert("label".into(), json!(name));
    let event = draft.id;
    drafts.push(draft);
    let world = IndexedWorld::new(connection, branch)?;
    let facts = TimelineStore::validate_batch(previous, previous.head_sequence, &drafts, &world)?;
    let sequence = facts.last().ok_or(TimelineError::NotFound)?.sequence;
    let receipt = Receipt::new(json!({"type": "joint_unity_checkpoint"}), drafts, facts);
    save_indexed_append(connection, branch, previous.head_sequence, key, &receipt)?;
    cartridges::checkpoint(connection, branch, event)?;
    Ok(Checkpoint {
        event,
        branch,
        sequence,
        label: name,
        snapshot,
    })
}

fn newest_checkpoint(
    connection: &Connection,
    branch: BranchId,
) -> Result<Checkpoint, TimelineError> {
    checkpoint_records(connection, branch)?
        .into_iter()
        .next()
        .ok_or_else(|| invalid("branch has no joint Unity checkpoint"))
}

fn validate_name(name: &str) -> Result<&str, TimelineError> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 120 || name.chars().any(char::is_control) {
        return Err(invalid("session name must contain 1 to 120 characters"));
    }
    Ok(name)
}

fn set_name(connection: &Connection, identity: Uuid, name: &str) -> Result<(), TimelineError> {
    connection.write(
        "INSERT INTO timeline_unity_names(identity,value) VALUES(?,?)
         ON CONFLICT(identity) DO UPDATE SET value=excluded.value",
        &[&identity.to_string(), validate_name(name)?],
    )
}

fn bind_legacy(connection: &Connection, save: &str, branch: BranchId) -> Result<(), TimelineError> {
    if save.trim().is_empty() || save.len() > 128 || save.chars().any(char::is_control) {
        return Err(invalid("invalid legacy Unity save id"));
    }
    let existing = connection.query(
        "SELECT branch_id FROM timeline_unity_legacy_saves WHERE save_id=?",
        &[save],
    )?;
    let branch = branch.0.to_string();
    match existing.as_slice() {
        [] => connection.write(
            "INSERT INTO timeline_unity_legacy_saves(save_id,branch_id) VALUES(?,?)",
            &[save, &branch],
        ),
        [row] if row[0] == branch => Ok(()),
        _ => Err(TimelineError::Conflict),
    }
}

impl SqliteTimelineRepository {
    pub(in crate::timeline) fn unity_player_task(
        &self,
        request: Uuid,
        character: CharacterId,
        selection: TimelineSelection,
        epoch: u64,
        fingerprint: &str,
    ) -> Result<Option<Value>, TimelineError> {
        let connection = self.connection()?;
        connection.exec("BEGIN IMMEDIATE")?;
        let result = (|| {
            guard_gameplay(&connection)?;
            if current_selection(&connection)? != selection
                || IndexedWorld::new(&connection, selection.branch_id)?.latest_reset(character)?
                    != epoch
            {
                return Err(TimelineError::ConcurrentWrite);
            }
            let active = branch_info(&connection, selection.branch_id)?;
            if hardcore_run(&connection, active.session_id)?.is_some() {
                return Err(invalid(
                    "Hardcore does not use the Sandbox delivery journal",
                ));
            }
            let branch = selection.branch_id.0.to_string();
            let character = character.to_string();
            let epoch = epoch.to_string();
            let rows = connection.query(
                "SELECT branch_id, character_id, epoch, fingerprint, terminal_json
                 FROM timeline_unity_player_tasks WHERE request_id=?",
                &[&request.to_string()],
            )?;
            match rows.as_slice() {
                [] => {
                    connection.write(
                        "INSERT INTO timeline_unity_player_tasks(request_id,branch_id,character_id,epoch,fingerprint)
                         VALUES(?,?,?,?,?)", &[&request.to_string(), &branch, &character, &epoch, fingerprint],
                    )?;
                    Ok(None)
                }
                [row]
                    if row[0] == branch
                        && row[1] == character
                        && row[2] == epoch
                        && row[3] == fingerprint =>
                {
                    if row[4].is_empty() {
                        Ok(None)
                    } else {
                        decode(&row[4]).map(Some)
                    }
                }
                _ => Err(TimelineError::Conflict),
            }
        })();
        match result {
            Ok(value) => {
                connection.exec("COMMIT")?;
                Ok(value)
            }
            Err(error) => {
                connection.exec("ROLLBACK")?;
                Err(error)
            }
        }
    }

    pub(in crate::timeline) fn stored_unity_failure(
        &self,
        request: Uuid,
        turn: crate::timeline::TimelineTurn,
        fingerprint: &str,
    ) -> Result<Value, TimelineError> {
        self.read_snapshot(|connection| {
            guard_sandbox_write(connection)?;
            let branch = turn.selection.branch_id;
            if current_selection(connection)? != turn.selection
                || IndexedWorld::new(connection, branch)?.latest_reset(turn.character)?
                    != turn.context_epoch
            {
                return Err(TimelineError::ConcurrentWrite);
            }
            let rows = connection.query(
                "SELECT terminal_json FROM timeline_unity_player_tasks
                 WHERE request_id=? AND branch_id=? AND character_id=? AND epoch=?
                   AND fingerprint=? AND terminal_json<>''",
                &[
                    &request.to_string(),
                    &branch.0.to_string(),
                    &turn.character.to_string(),
                    &turn.context_epoch.to_string(),
                    fingerprint,
                ],
            )?;
            let [row] = rows.as_slice() else {
                return Err(TimelineError::NotFound);
            };
            decode(&row[0])
        })
    }

    pub(in crate::timeline) fn only_actor_memory_since(
        &self,
        branch: BranchId,
        character: CharacterId,
        after: u64,
    ) -> Result<bool, TimelineError> {
        self.read_snapshot(|connection| {
            let other = connection.query(
                "SELECT 1 FROM timeline_events WHERE branch_id=? AND sequence>CAST(? AS INTEGER)
                 AND (json_extract(fact_json,'$.draft.kind') IS NOT 'CharacterMemoryChanged'
                      OR json_extract(fact_json,'$.draft.actor') IS NOT ?
                      OR COALESCE(json_extract(fact_json,'$.draft.payload.change.operation'),'')
                         NOT IN ('upsert','upsert_relation'))
                 LIMIT 1",
                &[
                    &branch.0.to_string(),
                    &after.to_string(),
                    &character.to_string(),
                ],
            )?;
            Ok(other.is_empty())
        })
    }

    pub(in crate::timeline) fn begin_unity_retry(
        &self,
        request: Uuid,
        previous: Uuid,
        attempt: Uuid,
        turn: crate::timeline::TimelineTurn,
        at: crate::timeline::ContextAnchor,
    ) -> Result<(), TimelineError> {
        let connection = self.connection()?;
        connection.exec("BEGIN IMMEDIATE")?;
        let result = (|| {
            guard_sandbox_write(&connection)?;
            // Recheck the admitted turn under the same writer lock as the receipt swap.
            let selection = current_selection(&connection)?;
            let branch = branch_info(&connection, selection.branch_id)?;
            if selection != turn.selection
                || at.branch_id != selection.branch_id.0
                || branch.head_sequence != at.through
                || IndexedWorld::new(&connection, selection.branch_id)?
                    .latest_reset(turn.character)?
                    != turn.context_epoch
                || super::read_primary_actor(&connection, branch.session_id, turn.character)?
                    .is_none_or(|actor| actor.key() != turn.owner)
            {
                return Err(TimelineError::ConcurrentWrite);
            }
            let id = request.to_string();
            let rows = connection.query(
                "SELECT terminal_json FROM timeline_unity_player_tasks
                 WHERE request_id=? AND branch_id=? AND character_id=? AND epoch=?",
                &[
                    &id,
                    &selection.branch_id.0.to_string(),
                    &turn.character.to_string(),
                    &turn.context_epoch.to_string(),
                ],
            )?;
            let [row] = rows.as_slice() else {
                return Err(TimelineError::Conflict);
            };
            if row[0].is_empty() {
                return Err(TimelineError::Conflict);
            }
            let frame: Value = decode(&row[0])?;
            if frame["status"] != "FAILED_ON_GENERATION" || frame["uid"] != json!(previous) {
                return Err(TimelineError::Conflict);
            }
            connection.write(
                "INSERT INTO timeline_unity_retry_attempts(request_id,attempt_id) VALUES(?,?)
                 ON CONFLICT(request_id) DO UPDATE SET attempt_id=excluded.attempt_id",
                &[&id, &attempt.to_string()],
            )?;
            connection.write(
                "UPDATE timeline_unity_player_tasks SET terminal_json='' WHERE request_id=?",
                &[&id],
            )
        })();
        match result {
            Ok(()) => connection.exec("COMMIT"),
            Err(error) => {
                connection.exec("ROLLBACK")?;
                Err(error)
            }
        }
    }

    pub(in crate::timeline) fn pending_unity_player_replies(
        &self,
    ) -> Result<Vec<(Uuid, CharacterId, super::TimelineFact)>, TimelineError> {
        self.read_snapshot(|connection| {
            let rows = connection.query(
                "SELECT t.request_id,t.character_id,e.fact_json FROM timeline_unity_player_tasks t
                 LEFT JOIN timeline_unity_retry_attempts a ON a.request_id=t.request_id
                 JOIN timeline_events e ON e.branch_id=t.branch_id
                    AND json_extract(e.fact_json,'$.draft.payload.request_id') IN (t.request_id,a.attempt_id)
                    AND json_extract(e.fact_json,'$.draft.kind')='CharacterMessage'
                    AND json_extract(e.fact_json,'$.draft.actor')=t.character_id
                 WHERE t.terminal_json=''", &[],
            )?;
            rows.into_iter().map(|row| Ok((
                super::parse_uuid(&row[0])?,
                CharacterId::parse(&row[1]).ok_or_else(|| invalid("invalid stored Unity recipient"))?,
                decode(&row[2])?,
            ))).collect()
        })
    }

    pub(in crate::timeline) fn interrupted_unity_retries(
        &self,
    ) -> Result<Vec<(Uuid, CharacterId, Uuid)>, TimelineError> {
        self.read_snapshot(|connection| {
            let rows = connection.query(
                "SELECT t.request_id,t.character_id,a.attempt_id
                 FROM timeline_unity_retry_attempts a
                 JOIN timeline_unity_player_tasks t ON t.request_id=a.request_id
                 WHERE t.terminal_json=''",
                &[],
            )?;
            rows.into_iter()
                .map(|row| {
                    Ok((
                        super::parse_uuid(&row[0])?,
                        CharacterId::parse(&row[1])
                            .ok_or_else(|| invalid("invalid stored Unity recipient"))?,
                        super::parse_uuid(&row[2])?,
                    ))
                })
                .collect()
        })
    }

    pub(in crate::timeline) fn finish_unity_player_task(
        &self,
        request: Uuid,
        terminal: &Value,
    ) -> Result<(), TimelineError> {
        self.connection()?.write(
            "UPDATE timeline_unity_player_tasks SET terminal_json=? WHERE request_id=? AND terminal_json=''",
            &[&encode(terminal)?, &request.to_string()],
        )
    }

    pub(in crate::timeline) fn hardcore_selected(
        &self,
        expected: TimelineSelection,
    ) -> Result<bool, TimelineError> {
        self.read_snapshot(|connection| {
            if self.view_selection(connection)? != Some(expected) {
                return Err(TimelineError::ConcurrentWrite);
            }
            let active = branch_info(connection, expected.branch_id)?;
            Ok(hardcore_run(connection, active.session_id)?.is_some())
        })
    }

    pub(in crate::timeline) fn unity_sandbox_write(&self) -> Result<(), TimelineError> {
        self.read_snapshot(|db| {
            self.write_selection(db, super::WriteScope::Sandbox)
                .map(|_| ())
        })
    }

    pub(in crate::timeline) fn unity_gameplay_ready(&self) -> Result<(), TimelineError> {
        self.read_snapshot(|db| {
            self.write_selection(db, super::WriteScope::Gameplay)
                .map(|_| ())
        })
    }

    pub(in crate::timeline) fn unity_admit_game_scope(
        &self,
        character: CharacterId,
        scope: Option<&HardcoreTurnScope>,
    ) -> Result<Option<super::CharacterOwner>, TimelineError> {
        self.read_snapshot(|connection| {
            let active = branch_info(connection, current_selection(connection)?.branch_id)?;
            match scope {
                None if hardcore_run(connection, active.session_id)?.is_none() => Ok(None),
                None => Err(invalid("Hardcore permits only exact in-game dialogue")),
                Some(scope) => Ok(Some(
                    instances::resolve(connection, character, scope)?.owner,
                )),
            }
        })
    }

    pub(in crate::timeline) fn unity_session_command(
        &mut self,
        command: &str,
        mut intent: Value,
    ) -> Result<Value, TimelineError> {
        if let Some(fields) = intent.as_object_mut() {
            fields.remove("req_id");
            fields.remove("action");
        }
        match command {
            "catalog" => self.read_snapshot(catalog),
            "hardcore_readiness" => self.read_snapshot(readiness),
            "status" => {
                let operation_id = input_id(&intent, "operation_id")?;
                self.read_snapshot(|connection| {
                    Ok(match find_operation(connection, operation_id)? {
                        Some(operation) => operation.wire(),
                        None => json!({"operation_id": id(operation_id), "state": "unknown"}),
                    })
                })
            }
            "rename" => {
                self.unity_write(|connection| {
                    ensure_ready(connection)?;
                    let identity = input_id(&intent, "identity")?;
                    if connection.query(
                    "SELECT 1 FROM timeline_branches WHERE branch_id=? OR session_id=? LIMIT 1",
                    &[&identity.to_string(), &identity.to_string()],
                )?.is_empty() {
                    return Err(TimelineError::NotFound);
                }
                    let name = intent["name"]
                        .as_str()
                        .ok_or_else(|| invalid("invalid Unity session name"))?;
                    set_name(connection, identity, name)?;
                    Ok((catalog(connection)?, true))
                })
            }
            "hardcore_actor_bind" | "hardcore_actor_death" => self.unity_write(|connection| {
                actor_scope(connection, &intent, command == "hardcore_actor_death")
            }),
            "hardcore_end" | "hardcore_reset" => self.unity_write(|connection| {
                end_hardcore(connection, &intent, command == "hardcore_reset")
            }),
            "prepare" | "reconnect" => {
                self.unity_write(|connection| prepare(connection, intent, command == "reconnect"))
            }
            "commit" | "ack" | "abort" => self.unity_write(|connection| {
                let operation_id = input_id(&intent, "operation_id")?;
                advance(connection, operation_id, command)
            }),
            _ => Err(invalid("Unity session command is unavailable")),
        }
    }

    fn unity_write<T>(
        &mut self,
        work: impl FnOnce(&Connection) -> Result<(T, bool), TimelineError>,
    ) -> Result<T, TimelineError> {
        let connection = self.connection()?;
        connection.exec("BEGIN IMMEDIATE")?;
        self.require_main()?;
        let result = work(&connection).and_then(|(value, changed)| {
            if changed {
                advance_revision(&connection, revision(&connection)?)?;
            }
            Ok((value, changed))
        });
        match result {
            Ok((value, changed)) => {
                self.commit_observed(&connection, changed)?;
                Ok(value)
            }
            Err(error) => {
                connection.exec("ROLLBACK")?;
                Err(error)
            }
        }
    }
}

fn catalog(connection: &Connection) -> Result<Value, TimelineError> {
    let active = current_selection(connection)?;
    let names = connection
        .query("SELECT identity,value FROM timeline_unity_names", &[])?
        .into_iter()
        .map(|mut row| (row.remove(0), row.remove(0)))
        .collect::<BTreeMap<_, _>>();
    let rows = connection.query(
        "SELECT branch_id FROM timeline_branches ORDER BY branch_id",
        &[],
    )?;
    let mut branches = Vec::with_capacity(rows.len());
    for row in rows {
        let branch = branch_info(connection, BranchId(super::parse_uuid(&row[0])?))?;
        let checkpoints = checkpoint_records(connection, branch.id)?;
        let legacy = connection.query(
            "SELECT save_id FROM timeline_unity_legacy_saves WHERE branch_id=? ORDER BY save_id LIMIT 1",
            &[&row[0]],
        )?;
        let branch_name = names.get(&row[0]).map(String::as_str).unwrap_or_else(|| {
            if branch.parent.is_none() {
                "Основная ветка"
            } else {
                "Ответвление"
            }
        });
        let run = hardcore_run(connection, branch.session_id)?;
        let mode = if run.is_some() { "hardcore" } else { "sandbox" };
        let default_name = if run.is_some() {
            "Хардкор"
        } else {
            "Песочница"
        };
        let session_name = names
            .get(&branch.session_id.0.to_string())
            .map_or(default_name, String::as_str);
        let ended = run.and_then(|run| run.ended);
        let mut row = json!({
            "branch_id": id(branch.id.0), "session_id": id(branch.session_id.0),
            "parent_branch_id": branch.parent.map(|parent| id(parent.0)),
            "head_sequence": branch.head_sequence, "fork_sequence": branch.fork_sequence,
            "checkpoints": checkpoints.iter().map(Checkpoint::wire).collect::<Vec<_>>(),
            "name": branch_name, "session_name": session_name, "game_mode": mode, "game_over": ended.is_some(),
            "legacy_save_id": legacy.first().map(|row| &row[0]),
        });
        if let Some(reset) = ended.filter(|value| value.starts_with("hardcore-reset-")) {
            row["hardcore_reset_id"] = json!(reset);
        }
        branches.push(row);
    }
    Ok(json!({
        "active_branch_id": id(active.branch_id.0), "branches": branches,
        "hardcore_version": 1, "hardcore_run_reset_version": 1,
        "hardcore_actor_identity_version": 1, "hardcore_actor_reset_version": 1,
        "pending": pending(connection)?.as_ref().map(Operation::wire),
    }))
}

fn readiness(connection: &Connection) -> Result<Value, TimelineError> {
    let active = branch_info(connection, current_selection(connection)?.branch_id)?;
    let run = hardcore_run(connection, active.session_id)?;
    let memory_ready = match &run {
        Some(run) => {
            run.branch == active.id
                && memory::validate(connection, active.session_id, active.id).is_ok()
        }
        None => memory::check_storage(connection).is_ok(),
    };
    Ok(json!({
        "contract_version": 1, "active_session_id": id(active.session_id.0), "active_branch_id": id(active.id.0),
        "active_mode": if run.is_some() { "hardcore" } else { "sandbox" },
        "active_game_over": run.is_some_and(|run| run.ended.is_some()),
        "critical_pending": pending(connection)?.is_some(),
        "capabilities": {
            "joint_sessions": true, "actor_identity": true, "actor_memory_reset": true,
            "exact_player_gameplay": true, "exact_single_owner_text_preview": true,
            "exact_dialogue": false, "exact_rag": false, "exact_tts": false,
        },
        "memory_state": if memory_ready { "ready" } else { "unknown" },
    }))
}

fn prepare(
    connection: &Connection,
    intent: Value,
    reconnect: bool,
) -> Result<(Value, bool), TimelineError> {
    let operation_id = input_id(&intent, "operation_id")?;
    if let Some(operation) = find_operation(connection, operation_id)? {
        return if operation.intent == intent {
            Ok((operation.wire(), false))
        } else {
            Err(TimelineError::Conflict)
        };
    }
    ensure_ready(connection)?;
    let request = Prepare::deserialize(&intent).map_err(|_| invalid("invalid Unity transition"))?;
    request.snapshot.validate()?;
    let selection = current_selection(connection)?;
    let active = branch_info(connection, selection.branch_id)?;
    if active.id.0 != request.expected_branch_id {
        return Err(TimelineError::ConcurrentWrite);
    }
    let active_run = hardcore_run(connection, active.session_id)?;
    let active_ended = active_run.as_ref().is_some_and(|run| run.ended.is_some());
    if active_run.is_some()
        && (matches!(request.kind, Kind::Fork | Kind::NewSession)
            || !request.runtime_events.is_empty())
    {
        return Err(invalid(
            "an Ironman run cannot fork or ingest template-scoped events",
        ));
    }
    if active_ended
        && !matches!(
            request.kind,
            Kind::HardcoreNew | Kind::Resume | Kind::SelectBranch
        )
    {
        return Err(invalid("the Ironman run has ended"));
    }
    if request.kind == Kind::NewSession
        && (reconnect || request.target_branch_id.is_some() || request.checkpoint_id.is_some())
    {
        return Err(invalid(
            "a new Sandbox story starts from the current joint checkpoint",
        ));
    }
    let initial_world = if request.kind == Kind::HardcoreNew {
        memory::check_storage(connection)?;
        if reconnect
            || request.target_branch_id.is_some()
            || request.checkpoint_id.is_some()
            || !connection
                .query(
                    "SELECT 1 FROM timeline_unity_hardcore_runs WHERE ended_event_id IS NULL",
                    &[],
                )?
                .is_empty()
        {
            return Err(invalid(
                "a new Ironman run requires independent state and no open run",
            ));
        }
        let world = request
            .initial_world
            .as_ref()
            .ok_or_else(|| invalid("missing pristine Ironman world"))?;
        world.validate()?;
        if world.scene == "SceneMenu"
            || world.snapshot_id == request.snapshot.snapshot_id
            || world.sha256 == request.snapshot.sha256
        {
            return Err(invalid(
                "an Ironman run requires a separate pristine playable snapshot",
            ));
        }
        Some(world.clone())
    } else {
        if request.initial_world.is_some() {
            return Err(invalid("only a new Ironman run accepts a pristine world"));
        }
        None
    };
    let menu_source = request.source_kind.as_deref();
    if let Some(kind) = menu_source {
        if reconnect
            || active_ended
            || request.expected_source_session_id != Some(active.session_id.0)
            || request.legacy_save_id.is_some()
            || !request.runtime_events.is_empty()
        {
            return Err(invalid("invalid menu source identity"));
        }
        match kind {
            "confirmed_menu_archive"
                if matches!(
                    request.kind,
                    Kind::HardcoreNew | Kind::Resume | Kind::SelectBranch
                ) => {}
            "unopened_sandbox"
                if request.kind == Kind::HardcoreNew
                    && active_run.is_none()
                    && active.parent.is_none()
                    && request.snapshot.scene == "SceneMenu"
                    && request.source_operation_id.is_none()
                    && checkpoint_records(connection, active.id)?.is_empty()
                    && connection
                        .query(
                            "SELECT 1 FROM timeline_unity_legacy_saves WHERE branch_id=?",
                            &[&active.id.0.to_string()],
                        )?
                        .is_empty() => {}
            _ => return Err(invalid("invalid menu source")),
        }
    } else if request.snapshot.scene == "SceneMenu" && !active_ended {
        return Err(invalid("the source checkpoint must be a playable world"));
    }
    if let Some(name) = request.name.as_deref() {
        validate_name(name)?;
    }
    let label = request.label.as_deref().unwrap_or("Контрольная точка");
    let label = validate_name(label)?.to_owned();
    let source = if menu_source == Some("confirmed_menu_archive") {
        let identity = request
            .source_operation_id
            .ok_or_else(|| invalid("missing menu archive operation"))?;
        let archive = find_operation(connection, identity)?.ok_or(TimelineError::NotFound)?;
        let checkpoint = newest_checkpoint(connection, active.id)?;
        if archive.state != State::Complete
            || archive.target_branch != active.id
            || archive.target_session != active.session_id.0
            || archive.target.snapshot != request.snapshot
            || checkpoint.snapshot != request.snapshot
            || !archive.confirms(connection, &checkpoint)?
        {
            return Err(TimelineError::Conflict);
        }
        checkpoint
    } else if active_ended {
        if reconnect || !request.runtime_events.is_empty() || request.legacy_save_id.is_some() {
            return Err(invalid("the ended Ironman archive is immutable"));
        }
        let checkpoint = newest_checkpoint(connection, active.id)?;
        if checkpoint.snapshot != request.snapshot {
            return Err(invalid(
                "the ended Ironman archive does not match the saved world",
            ));
        }
        checkpoint
    } else if reconnect {
        if !matches!(request.kind, Kind::Resume | Kind::Fork)
            || request.target_branch_id.is_some()
            || request.checkpoint_id.is_some()
            || !request.runtime_events.is_empty()
        {
            return Err(invalid(
                "reconnect requires resume or fork on the active branch",
            ));
        }
        checkpoint_records(connection, active.id)?
            .into_iter()
            .find(|item| item.snapshot == request.snapshot)
            .ok_or_else(|| invalid("the saved world has no joint Rust checkpoint"))?
    } else {
        let source = write_checkpoint(
            connection,
            active.id,
            label,
            request.snapshot,
            request.runtime_events,
            &format!("unity:source:{operation_id}"),
        )?;
        if let Some(legacy) = request.legacy_save_id.as_deref() {
            bind_legacy(connection, legacy, active.id)?;
        }
        source
    };
    let requested = request.target_branch_id.map(BranchId).unwrap_or(active.id);
    let selected = branch_info(connection, requested)?;
    let selected_run = hardcore_run(connection, selected.session_id)?;
    if (request.kind == Kind::Fork && selected.session_id != active.session_id)
        || (request.kind == Kind::SelectBranch && selected_run.is_some())
        || (request.kind == Kind::Resume && selected_run.is_some_and(|run| run.ended.is_some()))
        || request
            .expected_target_session_id
            .is_some_and(|session| session != selected.session_id.0)
    {
        return Err(invalid(
            "target does not match the requested session or mode",
        ));
    }
    let target = match request.kind {
        Kind::NewSession => source.clone(),
        Kind::HardcoreNew => Checkpoint {
            snapshot: initial_world.expect("initial world validated"),
            ..source.clone()
        },
        Kind::Checkpoint | Kind::Fork
            if !reconnect && request.checkpoint_id.is_none() && requested == active.id =>
        {
            source.clone()
        }
        Kind::Resume | Kind::Fork if reconnect => source.clone(),
        Kind::Resume | Kind::SelectBranch => {
            if request.kind == Kind::SelectBranch && requested == active.id {
                return Err(invalid(
                    "selecting a branch requires another existing branch",
                ));
            }
            let checkpoint = newest_checkpoint(connection, requested)?;
            if request
                .checkpoint_id
                .is_some_and(|id| checkpoint.event.0 != id)
            {
                return Err(invalid("resume requires the last joint checkpoint"));
            }
            checkpoint
        }
        Kind::Fork => {
            let expected = request
                .checkpoint_id
                .ok_or_else(|| invalid("fork requires a joint checkpoint"))?;
            checkpoint_records(connection, requested)?
                .into_iter()
                .find(|item| item.event.0 == expected)
                .ok_or_else(|| invalid("unknown joint checkpoint"))?
        }
        Kind::Checkpoint => return Err(invalid("checkpoint must target the active branch")),
    };
    let target_head = branch_info(connection, target.branch)?.head_sequence;
    let source_head = branch_info(connection, active.id)?.head_sequence;
    let target_hardcore = hardcore_run(connection, selected.session_id)?.is_some();
    if request.kind == Kind::Resume && target_hardcore {
        memory::validate(connection, selected.session_id, selected.id)?;
        if newest_checkpoint(connection, target.branch)?.event != target.event {
            return Err(invalid(
                "Ironman can only continue from its latest joint checkpoint",
            ));
        }
        memory::validate_resume(connection, &target)?;
    }
    if request.kind == Kind::Resume
        && !target_hardcore
        && read_page(
            connection,
            target.branch,
            target.sequence,
            None,
            i64::MAX as usize,
            None,
        )?
        .iter()
        .any(|fact| fact.draft.kind != EventKind::Checkpoint)
    {
        return Err(invalid(
            "saved world precedes later events; fork to retain that future",
        ));
    }
    let (target_branch, target_session) = match request.kind {
        Kind::HardcoreNew | Kind::NewSession => (BranchId::new(), SessionId::new()),
        Kind::Fork => (BranchId::new(), selected.session_id),
        _ => (target.branch, selected.session_id),
    };
    let staged = select_branch_in_transaction(connection, active.id, Some(selection))?;
    let operation = Operation {
        operation_id,
        intent,
        kind: request.kind,
        state: State::Prepared,
        source,
        target,
        target_branch,
        target_session: target_session.0,
        staged_generation: staged.generation,
        source_head,
        target_head,
    };
    save_operation(connection, &operation)?;
    Ok((operation.wire(), true))
}

/// Materialize a new independent Sandbox root from the confirmed source prefix.
/// Preserve historical facts and witness knowledge at their original positions,
/// namespace generation identities, and leave the source's transition receipts
/// and branch/checkpoint controls in its own session.
fn copy_sandbox_checkpoint(
    store: &mut TimelineStore,
    source: &Checkpoint,
    session: SessionId,
    root: BranchId,
) -> Result<(), TimelineError> {
    let mut requests = BTreeMap::<Uuid, Uuid>::new();
    let mut drafts = Vec::new();
    for fact in store
        .world(source.branch)?
        .into_iter()
        .take_while(|fact| fact.sequence <= source.sequence)
    {
        let mut draft = fact.draft;
        if matches!(
            draft.kind,
            EventKind::Checkpoint
                | EventKind::BranchCreated
                | EventKind::RegenerateAdmitted
                | EventKind::RegenerateAbandoned
                | EventKind::RegenerateMayHaveDispatched
        ) {
            let original_kind = draft.kind;
            draft.kind = EventKind::SessionNote;
            draft.actor = None;
            draft.links.clear();
            draft.external_message_id = None;
            draft.payload.clear();
            draft.payload.insert("copied_control".into(), json!({"kind": original_kind, "source_branch": fact.branch_id, "sequence": fact.sequence}));
        } else {
            if let Some(request) = draft
                .payload
                .get("request_id")
                .and_then(Value::as_str)
                .and_then(|value| Uuid::parse_str(value).ok())
            {
                if draft.kind == EventKind::CharacterMessage {
                    draft
                        .payload
                        .entry("diagnostic_request_id".to_owned())
                        .or_insert_with(|| json!(request));
                }
                let copied = requests.entry(request).or_insert_with(Uuid::new_v4);
                draft.payload.insert("request_id".into(), json!(copied));
            }
            if let Some(context) = draft
                .payload
                .get_mut("context")
                .and_then(Value::as_object_mut)
            {
                if context.contains_key("branch_id") {
                    context.insert("branch_id".into(), json!(root.0));
                }
            }
            if draft.kind == EventKind::GameStateCaptured {
                let data = draft
                    .payload
                    .get_mut("game_state")
                    .ok_or_else(|| invalid("copied game state is missing"))?;
                let mut slot = crate::games::GameSlot::deserialize(&*data)
                    .map_err(|_| invalid("invalid copied game state"))?;
                slot.bind_branch(root);
                *data = serde_json::to_value(slot)
                    .map_err(|_| invalid("cannot serialize copied game state"))?;
            }
        }
        drafts.push(draft);
    }
    store.create_session(session, root)?;
    if !drafts.is_empty() {
        store.append(
            root,
            0,
            "unity:sandbox-story-origin",
            json!({"source_branch":source.branch, "source_checkpoint":source.event}),
            drafts,
        )?;
    }
    Ok(())
}

fn advance(
    connection: &Connection,
    identity: Uuid,
    command: &str,
) -> Result<(Value, bool), TimelineError> {
    let mut operation = find_operation(connection, identity)?.ok_or(TimelineError::NotFound)?;
    match (command, operation.state) {
        ("commit", State::Prepared) => {
            let expected = TimelineSelection {
                branch_id: operation.source.branch,
                generation: operation.staged_generation,
            };
            if current_selection(connection)? != expected
                || branch_info(connection, operation.source.branch)?.head_sequence
                    != operation.source_head
                || branch_info(connection, operation.target.branch)?.head_sequence
                    != operation.target_head
            {
                return Err(TimelineError::ConcurrentWrite);
            }
            if operation.kind == Kind::Fork {
                let mut store = super::load(connection)?;
                store.fork(
                    operation.target.branch,
                    operation.target.event,
                    operation.target_branch,
                )?;
                save_branch(connection, &store, operation.target_branch)?;
                cartridges::inherit(connection, &operation.target, operation.target_branch)?;
                write_checkpoint(
                    connection,
                    operation.target_branch,
                    "Начало ветки".into(),
                    operation.target.snapshot.clone(),
                    BTreeMap::new(),
                    &format!("unity:target:{identity}"),
                )?;
                let name = operation.intent["name"].as_str().unwrap_or("Ответвление");
                set_name(connection, operation.target_branch.0, name)?;
            }
            if matches!(operation.kind, Kind::HardcoreNew | Kind::NewSession) {
                let mut store = super::load(connection)?;
                let session = SessionId(operation.target_session);
                let hardcore = operation.kind == Kind::HardcoreNew;
                if hardcore {
                    store.create_session(session, operation.target_branch)?;
                } else {
                    copy_sandbox_checkpoint(
                        &mut store,
                        &operation.target,
                        session,
                        operation.target_branch,
                    )?;
                }
                save_session_root(connection, &store, session, operation.target_branch)?;
                if hardcore {
                    connection.write(
                        "INSERT INTO timeline_unity_hardcore_runs(session_id,branch_id) VALUES(?,?)",
                        &[&session.0.to_string(), &operation.target_branch.0.to_string()],
                    )?;
                }
                if !hardcore {
                    cartridges::inherit(connection, &operation.target, operation.target_branch)?;
                }
                operation.target = write_checkpoint(
                    connection,
                    operation.target_branch,
                    if hardcore {
                        "Начало прохождения"
                    } else {
                        "Начало ветки"
                    }
                    .into(),
                    operation.target.snapshot.clone(),
                    BTreeMap::new(),
                    &format!("unity:target:{identity}"),
                )?;
                let name = operation.intent["name"].as_str().unwrap_or(if hardcore {
                    "Хардкор"
                } else {
                    "Новая история"
                });
                set_name(connection, session.0, name)?;
                set_name(connection, operation.target_branch.0, name)?;
            }
            let target_session = SessionId(operation.target_session);
            if let Some(run) = hardcore_run(connection, target_session)? {
                if run.ended.is_some() || run.branch != operation.target_branch {
                    return Err(TimelineError::Conflict);
                }
                memory::validate(connection, target_session, operation.target_branch)?;
            }
            select_branch_in_transaction(connection, operation.target_branch, Some(expected))?;
            operation.state = State::Committed;
        }
        ("ack", State::Committed) => operation.state = State::Complete,
        ("abort", State::Prepared) => operation.state = State::Aborted,
        ("commit", State::Committed | State::Complete)
        | ("ack", State::Complete | State::Aborted)
        | ("abort", State::Aborted) => return Ok((operation.wire(), false)),
        _ => return Err(TimelineError::Conflict),
    }
    save_operation(connection, &operation)?;
    Ok((operation.wire(), true))
}
