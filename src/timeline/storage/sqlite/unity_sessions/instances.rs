//! Exact Unity identity is scoped to a run. Only the explicitly assigned primary
//! binding uses the existing template index. Other actors replay private receipts
//! through TimelineStore so no template-indexed reset can erase a sibling.
use super::super::{insert_actor, parse_u64, read_actors, read_primary_actor};
use super::{
    BranchId, CharacterId, Connection, EventDraft, EventKind, HardcoreTurnScope, Receipt,
    SessionId, SqliteTimelineRepository, TimelineError, TimelineStore, current_selection, decode,
    encode, exact_run, invalid,
};
use crate::timeline::HardcoreActorSnapshot;
use crate::timeline::domain::{ActorId, ActorKey, CharacterOwner, TimelineFact, character_view};
use serde_json::{Value, json};

mod scoped;

const TABLE: &str = "
CREATE TABLE IF NOT EXISTS timeline_unity_hardcore_actors(
    session_id TEXT NOT NULL REFERENCES timeline_unity_hardcore_runs(session_id),
    actor_id TEXT NOT NULL,
    template_id TEXT NOT NULL,
    epoch INTEGER NOT NULL CHECK(epoch>=0),
    owner_id TEXT NOT NULL UNIQUE REFERENCES timeline_actors(actor_id),
    private_head INTEGER NOT NULL DEFAULT 0 CHECK(private_head>=0),
    PRIMARY KEY(session_id,actor_id)
);
CREATE TABLE IF NOT EXISTS timeline_unity_actor_receipts(
    owner_id TEXT NOT NULL REFERENCES timeline_unity_hardcore_actors(owner_id),
    first_sequence INTEGER NOT NULL CHECK(first_sequence>0),
    operation_key TEXT NOT NULL,
    receipt_json TEXT NOT NULL,
    PRIMARY KEY(owner_id,first_sequence),
    UNIQUE(owner_id,operation_key)
);";

pub(in crate::timeline::storage::sqlite) fn initialize(
    db: &Connection,
) -> Result<(), TimelineError> {
    let columns = db.query(
        "SELECT name FROM pragma_table_info('timeline_unity_hardcore_actors')",
        &[],
    )?;
    let names = columns
        .iter()
        .map(|row| row[0].as_str())
        .collect::<Vec<_>>();
    if names.is_empty()
        || names
            == [
                "session_id",
                "actor_id",
                "template_id",
                "epoch",
                "owner_id",
                "private_head",
            ]
    {
        return db.exec(TABLE);
    }
    if names != ["session_id", "actor_id", "template_id", "epoch"] {
        return Err(invalid("unknown Hardcore binding schema"));
    }
    // Called inside open's BEGIN IMMEDIATE. The old schema admitted one actor
    // per template. A missing primary must fail the migration, never drop a row.
    db.exec("ALTER TABLE timeline_unity_hardcore_actors RENAME TO timeline_unity_single_actors")?;
    db.exec(TABLE)?;
    db.exec(
        "INSERT INTO timeline_unity_hardcore_actors(session_id,actor_id,template_id,epoch,owner_id)
        SELECT a.session_id,a.actor_id,a.template_id,a.epoch,o.actor_id
        FROM timeline_unity_single_actors a LEFT JOIN timeline_actors o
        ON o.session_id=a.session_id AND o.template=a.template_id AND o.role='primary';
        DROP TABLE timeline_unity_single_actors;",
    )
}

pub(super) struct Binding {
    pub actor: String,
    pub owner: CharacterOwner,
    pub epoch: u64,
    head: u64,
}

pub(super) fn validated_bindings(
    db: &Connection,
    session: SessionId,
) -> Result<Vec<Binding>, TimelineError> {
    let owners = read_actors(db, session)?;
    let bad = || invalid("inconsistent Hardcore actor ownership");
    if CharacterId::ALL
        .into_iter()
        .any(|id| !owners.iter().any(|o| o.is_primary() && o.template() == id))
    {
        return Err(bad());
    }
    let rows = db.query(
        "SELECT actor_id,template_id,epoch,owner_id,private_head
         FROM timeline_unity_hardcore_actors WHERE session_id=?",
        &[&session.0.to_string()],
    )?;
    let mut bindings = Vec::new();
    for row in rows {
        let owner = *owners
            .iter()
            .find(|o| o.actor().0.to_string() == row[3])
            .ok_or_else(bad)?;
        let head = parse_u64(&row[4])?;
        if !super::memory::valid_actor(&row[0])
            || owner.template().as_str() != row[1]
            || (owner.is_primary() && head != 0)
        {
            return Err(bad());
        }
        bindings.push(Binding {
            actor: row[0].clone(),
            owner,
            epoch: parse_u64(&row[2])?,
            head,
        });
    }
    if owners
        .iter()
        .any(|o| !o.is_primary() && !bindings.iter().any(|b| b.owner == *o))
        || bindings.iter().any(|b| {
            !b.owner.is_primary()
                && !bindings
                    .iter()
                    .any(|p| p.owner.is_primary() && p.owner.template() == b.owner.template())
        })
    {
        return Err(bad());
    }
    Ok(bindings)
}

pub(super) fn bind(
    db: &Connection,
    session: SessionId,
    actor: &str,
    template: CharacterId,
) -> Result<(Binding, bool), TimelineError> {
    let bindings = validated_bindings(db, session)?;
    let secondary = bindings.iter().any(|b| b.owner.template() == template);
    if let Some(binding) = bindings.into_iter().find(|b| b.actor == actor) {
        if binding.owner.template() != template {
            return Err(TimelineError::Conflict);
        }
        return Ok((binding, false));
    }
    let owner = if secondary {
        let owner = CharacterOwner::instance(ActorKey::new(session, ActorId::new()), template);
        insert_actor(db, owner)?;
        owner
    } else {
        read_primary_actor(db, session, template)?.ok_or(TimelineError::NotFound)?
    };
    db.write("INSERT INTO timeline_unity_hardcore_actors(session_id,actor_id,template_id,epoch,owner_id) VALUES(?,?,?,0,?)",
      &[&session.0.to_string(),actor,template.as_str(),&owner.actor().0.to_string()])?;
    Ok((
        Binding {
            actor: actor.to_owned(),
            owner,
            epoch: 0,
            head: 0,
        },
        true,
    ))
}

pub(super) fn resolve(
    db: &Connection,
    character: CharacterId,
    scope: &HardcoreTurnScope,
) -> Result<Binding, TimelineError> {
    exact_run(db, scope.session_id, scope.branch_id)?;
    validated_bindings(db, scope.session_id)?
        .into_iter()
        .find(|b| {
            b.actor == scope.actor_instance_id
                && b.epoch == scope.epoch
                && b.owner.template() == character
                && scope.character_id == character
        })
        .ok_or(TimelineError::Conflict)
}

pub(super) fn primary_event(draft: &EventDraft, template: CharacterId) -> bool {
    match draft.kind {
        EventKind::GameStarted
        | EventKind::GameAction
        | EventKind::GameEnded
        | EventKind::GameStateCaptured
        | EventKind::ReminderScheduled
        | EventKind::ReminderUpdated
        | EventKind::ReminderDeleted
        | EventKind::ReminderFired
        | EventKind::ReminderDeliveryFailed
        | EventKind::ReminderDeliverySettled
        | EventKind::ReminderDeliveryRetried
        | EventKind::ReminderToolResult => {
            draft.actor.as_deref() == Some(template.as_str())
                && draft.observers.len() == 1
                && draft.observers.contains(&template)
        }
        _ => allowed(draft, template, false),
    }
}

fn allowed(draft: &EventDraft, template: CharacterId, reset: bool) -> bool {
    if draft.observers.len() != 1 || !draft.observers.contains(&template) {
        return false;
    }
    let actor = draft.actor.as_deref();
    match draft.kind {
        EventKind::CharacterContextReset => {
            reset && actor.is_none() && draft.payload.contains_key("hardcore_death_id")
        }
        EventKind::PlayerMessage => actor == Some("player"),
        EventKind::CharacterMemoryChanged => actor == Some(template.as_str()),
        EventKind::UnityEvent => {
            actor.is_none()
                && draft.links.is_empty()
                && draft.payload.len() == 1
                && draft.payload.get("text").is_some_and(Value::is_string)
        }
        EventKind::CharacterMessage
        | EventKind::CharacterObservation
        | EventKind::CharacterStateChanged
        | EventKind::CharacterVariablesChanged
        | EventKind::CharacterWorkingStateReplaced => actor == Some(template.as_str()),
        _ => false,
    }
}

// Private receipts have their own sequence and reset boundary. Validate links against
// the owner's projected facts, including earlier changes in this same receipt.
fn validate_private_memory(
    book: &mut crate::memory::CharacterMemories,
    drafts: &[EventDraft],
) -> Result<(), TimelineError> {
    for draft in drafts {
        match draft.kind {
            EventKind::CharacterContextReset => *book = Default::default(),
            EventKind::CharacterMemoryChanged => {
                let change = serde_json::from_value(
                    draft
                        .payload
                        .get("change")
                        .ok_or_else(|| invalid("missing private memory change"))?
                        .clone(),
                )
                .map_err(|_| invalid("invalid private memory change"))?;
                use crate::timeline::domain::MemoryChange;
                if !matches!(
                    &change,
                    MemoryChange::Upsert(_)
                        | MemoryChange::UpsertRelation(_)
                        | MemoryChange::ReplaceExtractedRelations(_)
                ) {
                    return Err(invalid("unsupported private memory change"));
                }
                book.apply_committed_at(&change, Some(draft.occurred_at_unix_ms))
                    .map_err(TimelineError::Invalid)?;
            }
            _ => {}
        }
    }
    Ok(())
}

pub(super) fn check_links(
    drafts: &[EventDraft],
    mut knows: impl FnMut(crate::identity::EventId) -> Result<bool, TimelineError>,
) -> Result<(), TimelineError> {
    for (index, draft) in drafts.iter().enumerate() {
        for link in &draft.links {
            if !drafts[..index]
                .iter()
                .any(|prior| prior.id == link.event_id)
                && !knows(link.event_id)?
            {
                return Err(TimelineError::Conflict);
            }
        }
    }
    Ok(())
}

pub(super) fn load(
    db: &Connection,
    branch: BranchId,
    b: &Binding,
) -> Result<TimelineStore, TimelineError> {
    load_for_append(db, branch, b, &[])
}

fn load_for_append(
    db: &Connection,
    branch: BranchId,
    b: &Binding,
    pending: &[EventDraft],
) -> Result<TimelineStore, TimelineError> {
    let bad = || invalid("invalid private Hardcore actor receipt");
    let mut store = TimelineStore::load_persisted(vec![super::super::Branch {
        info: super::super::BranchInfo {
            id: branch,
            session_id: b.owner.session(),
            parent: None,
            fork_sequence: 0,
            head_sequence: 0,
            checkpoint: None,
        },
        events: Vec::new(),
        receipts: Default::default(),
    }])?;
    let mut head = 0;
    let mut epoch = 0u64;
    let mut memories = crate::memory::CharacterMemories::default();
    let receipts = db.query(
        "SELECT first_sequence,operation_key,receipt_json
         FROM timeline_unity_actor_receipts WHERE owner_id=? ORDER BY first_sequence",
        &[&b.owner.actor().0.to_string()],
    )?;
    for row in receipts {
        let r: Receipt = decode(&row[2])?;
        let mut identity = r.command.clone();
        if let Some(fields) = identity.as_object_mut()
            && let Some(command) = fields.remove("operation")
            && !command.is_object()
        {
            return Err(bad());
        }
        if parse_u64(&row[0])? != head + 1
            || identity
                != json!({"actor_id":b.actor,"owner_id":b.owner.actor().0.to_string(),"epoch":epoch})
            || r.drafts.is_empty()
            || !r
                .drafts
                .iter()
                .all(|d| allowed(d, b.owner.template(), true))
        {
            return Err(bad());
        }
        if r.drafts
            .iter()
            .any(|d| d.kind == EventKind::CharacterContextReset)
        {
            if r.drafts.len() != 1 {
                return Err(bad());
            }
            epoch += 1;
        }
        check_links(&r.drafts, |event| {
            store.knows(branch, b.owner.template(), event, None)
        })?;
        validate_private_memory(&mut memories, &r.drafts)?;
        let facts = store.append(branch, head, &row[1], r.command, r.drafts)?;
        if facts != r.result {
            return Err(bad());
        }
        head = store.branch(branch)?.head_sequence;
    }
    if head != b.head || epoch != b.epoch {
        return Err(bad());
    }
    check_links(pending, |event| {
        store.knows(branch, b.owner.template(), event, None)
    })?;
    validate_private_memory(&mut memories, pending)?;
    Ok(store)
}

fn append(
    db: &Connection,
    branch: BranchId,
    b: &Binding,
    key: &str,
    drafts: Vec<EventDraft>,
) -> Result<(Vec<TimelineFact>, bool), TimelineError> {
    let mut store = load_for_append(db, branch, b, &drafts)?;
    let owner = b.owner.actor().0.to_string();
    let command = json!({"actor_id":b.actor,"owner_id":owner,"epoch":b.epoch});
    let facts = store.append(branch, b.head, key, command.clone(), drafts.clone())?;
    let head = store.branch(branch)?.head_sequence;
    persist(
        db,
        b,
        key,
        Receipt::new(command, drafts, facts.clone()),
        head,
    )?;
    Ok((facts, head != b.head))
}

fn persist(
    db: &Connection,
    b: &Binding,
    key: &str,
    receipt: Receipt,
    head: u64,
) -> Result<(), TimelineError> {
    let owner = b.owner.actor().0.to_string();
    if head == b.head {
        return Ok(());
    }
    db.write("INSERT INTO timeline_unity_actor_receipts(owner_id,first_sequence,operation_key,receipt_json) VALUES(?,?,?,?)",
        &[&owner,&(b.head+1).to_string(),key,&encode(&receipt)?])?;
    db.write(
        "UPDATE timeline_unity_hardcore_actors SET private_head=? WHERE owner_id=?",
        &[&head.to_string(), &owner],
    )?;
    Ok(())
}

/// Only for a newly allocated, empty secondary journal in the import transaction.
/// Reuse normal replay validation after all death receipts have been installed.
pub(super) fn restore_private(
    db: &Connection,
    branch: BranchId,
    mut binding: Binding,
    receipts: Vec<(String, Receipt)>,
) -> Result<(), TimelineError> {
    if binding.owner.is_primary() || binding.head != 0 || binding.epoch != 0 {
        return Err(invalid("expected empty private journal"));
    }
    let mut memories = crate::memory::CharacterMemories::default();
    for (key, mut receipt) in receipts {
        for draft in &mut receipt.drafts {
            if draft.kind == EventKind::PlayerMessage && draft.actor.as_deref() == Some("Player") {
                draft.actor = Some("player".into());
            }
            if !allowed(draft, binding.owner.template(), true) {
                return Err(invalid("unsupported private import event"));
            }
        }
        validate_private_memory(&mut memories, &receipt.drafts)?;
        let reset = receipt
            .drafts
            .iter()
            .any(|d| d.kind == EventKind::CharacterContextReset);
        if receipt.result.len() != receipt.drafts.len() || receipt.drafts.is_empty() {
            return Err(invalid("empty private operation"));
        }
        for (index, (fact, draft)) in receipt.result.iter_mut().zip(&receipt.drafts).enumerate() {
            if fact.sequence != binding.head + 1 + index as u64
                || fact.session_id != binding.owner.session()
                || fact.branch_id != branch
            {
                return Err(invalid("private import order"));
            }
            fact.draft = draft.clone();
        }
        receipt.command = json!({"actor_id":binding.actor,"owner_id":binding.owner.actor().0.to_string(),
            "epoch":binding.epoch,"operation":receipt.command});
        let head = binding.head + receipt.drafts.len() as u64;
        persist(db, &binding, &format!("python:{key}"), receipt, head)?;
        binding.head = head;
        if reset {
            binding.epoch += 1;
        }
    }
    Ok(())
}

pub(super) fn reset(
    db: &Connection,
    branch: BranchId,
    b: &Binding,
    key: &str,
    draft: EventDraft,
) -> Result<(), TimelineError> {
    append(db, branch, b, key, vec![draft]).map(|_| ())
}

impl SqliteTimelineRepository {
    /// Resolve a current exact lease. A primary read is allowed only after
    /// checking its persisted actor ID, run, template and epoch.
    pub fn hardcore_actor_view(
        &self,
        scope: &HardcoreTurnScope,
    ) -> Result<HardcoreActorSnapshot, TimelineError> {
        self.require_main()?;
        self.read_snapshot(|db| {
            let b = resolve(db, scope.character_id, scope)?;
            let branch = scope.branch_id;
            let (head, facts) = if b.owner.is_primary() {
                let info = super::branch_info(db, branch)?;
                (
                    info.head_sequence,
                    super::read_page(
                        db,
                        branch,
                        0,
                        None,
                        i64::MAX as usize,
                        Some(scope.character_id),
                    )?,
                )
            } else {
                (b.head, load(db, branch, &b)?.world(branch)?)
            };
            Ok(HardcoreActorSnapshot {
                scope: scope.clone(),
                owner: b.owner,
                selection: current_selection(db)?,
                head,
                memories: crate::timeline::character_projection::character_memories_at(
                    &facts,
                    scope.character_id,
                )?,
                known: character_view(&facts, scope.character_id),
            })
        })
    }

    /// The caller must carry the exact snapshot fence through generation.
    /// Primary writes still use the existing guarded gameplay pipeline.
    pub fn append_hardcore_instance(
        &mut self,
        snapshot: &HardcoreActorSnapshot,
        key: &str,
        drafts: Vec<EventDraft>,
    ) -> Result<Vec<TimelineFact>, TimelineError> {
        self.unity_write(|db| {
            let scope = &snapshot.scope;
            let b = resolve(db, scope.character_id, scope)?;
            if b.owner != snapshot.owner
                || b.owner.is_primary()
                || current_selection(db)? != snapshot.selection
                || b.head != snapshot.head
            {
                return Err(TimelineError::ConcurrentWrite);
            }
            if key.starts_with("unity:death:")
                || drafts.is_empty()
                || drafts
                    .iter()
                    .any(|d| !allowed(d, scope.character_id, false))
            {
                return Err(invalid("invalid private Hardcore actor event"));
            }
            append(db, scope.branch_id, &b, key, drafts)
        })
    }
}
