use std::collections::{HashMap, HashSet};

use chrono::{DateTime, FixedOffset};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::identity::{ActorId, CharacterId, EventId};

use super::{
    index::{AppendIndex, WorldIndex, WorldLookup},
    messages::CharacterMessageProjection,
    model::{
        ActorKey, BranchId, BranchInfo, CausalRelation, CharacterOwner, EventDraft, EventKind,
        KnownEvent, SessionId, TimelineError, TimelineFact,
    },
    projection::{character_view, present_characters},
    provenance::SessionProvenance,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Receipt {
    pub(crate) command: Value,
    pub(crate) drafts: Vec<EventDraft>,
    pub(crate) result: Vec<TimelineFact>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Branch {
    pub(crate) info: BranchInfo,
    pub(crate) events: Vec<TimelineFact>,
    pub(crate) receipts: HashMap<String, Receipt>,
}

#[derive(Debug, Default)]
pub struct TimelineStore {
    branches: HashMap<BranchId, Branch>,
    indexes: HashMap<BranchId, WorldIndex>,
    provenance: HashMap<SessionId, SessionProvenance>,
    owners: HashMap<SessionId, Vec<CharacterOwner>>,
    commit_updates: Option<tokio::sync::watch::Sender<()>>,
}

// A cloned world is a detached snapshot, never a second observed owner.
impl Clone for TimelineStore {
    fn clone(&self) -> Self {
        Self {
            branches: self.branches.clone(),
            indexes: self.indexes.clone(),
            provenance: self.provenance.clone(),
            owners: self.owners.clone(),
            commit_updates: None,
        }
    }
}

impl Receipt {
    pub(crate) fn new(command: Value, drafts: Vec<EventDraft>, result: Vec<TimelineFact>) -> Self {
        Self {
            command,
            drafts,
            result,
        }
    }

    pub(crate) fn matches(&self, command: &Value, drafts: &[EventDraft]) -> bool {
        &self.command == command
            && self.drafts.len() == drafts.len()
            && self
                .drafts
                .iter()
                .zip(drafts)
                .all(|(left, right)| left.same_intent(right))
    }

    #[cfg(feature = "sqlite-system")]
    pub(crate) fn result(&self) -> &[TimelineFact] {
        &self.result
    }
}

impl TimelineStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn attach_commit_observer(&mut self, updates: tokio::sync::watch::Sender<()>) {
        self.commit_updates = Some(updates);
    }

    fn publish_commit(&self) {
        if let Some(updates) = &self.commit_updates {
            updates.send_replace(());
        }
    }

    pub(super) fn inspection_branches(&self) -> impl Iterator<Item = BranchInfo> + '_ {
        self.branches.values().map(|branch| branch.info)
    }

    pub(crate) fn persisted_branches(&self) -> Vec<Branch> {
        let mut branches: Vec<_> = self.branches.values().cloned().collect();
        branches.sort_by_key(|branch| branch.info.id.0);
        branches
    }

    pub fn session_provenance(&self, session: SessionId) -> Option<&SessionProvenance> {
        self.provenance.get(&session)
    }

    pub(crate) fn owners(&self, session: SessionId) -> &[CharacterOwner] {
        self.owners.get(&session).map_or(&[], Vec::as_slice)
    }

    pub(crate) fn primary_owner(
        &self,
        session: SessionId,
        template: CharacterId,
    ) -> Option<CharacterOwner> {
        self.owners
            .get(&session)?
            .iter()
            .find(|owner| owner.is_primary() && owner.template() == template)
            .copied()
    }

    /// One instance key belongs to exactly one template, and a session holds at
    /// most one primary instance per template. Additional instances of the same
    /// template stay allowed.
    pub(crate) fn bind_owner(&mut self, owner: CharacterOwner) -> Result<(), TimelineError> {
        if let Some(existing) = self
            .owners
            .values()
            .flatten()
            .find(|existing| existing.actor() == owner.actor())
        {
            return if *existing == owner {
                Ok(())
            } else {
                Err(TimelineError::Conflict)
            };
        }
        if owner.is_primary()
            && self
                .primary_owner(owner.session(), owner.template())
                .is_some()
        {
            return Err(TimelineError::Conflict);
        }
        self.owners.entry(owner.session()).or_default().push(owner);
        Ok(())
    }

    /// Creates the primary instance of one template only when the session has
    /// none. Callers use this at session creation, never to repair an open session.
    pub(crate) fn ensure_primary_owner(
        &mut self,
        session: SessionId,
        template: CharacterId,
    ) -> Result<CharacterOwner, TimelineError> {
        if let Some(owner) = self.primary_owner(session, template) {
            return Ok(owner);
        }
        let owner = CharacterOwner::primary(ActorKey::new(session, ActorId::new()), template);
        self.bind_owner(owner)?;
        Ok(owner)
    }

    pub(crate) fn load_persisted_with_provenance(
        branches: Vec<Branch>,
        provenance: Vec<(SessionId, SessionProvenance)>,
    ) -> Result<Self, TimelineError> {
        let mut store = Self::load_persisted(branches)?;
        for (session, source) in provenance {
            if store.provenance.insert(session, source).is_some() {
                return Err(TimelineError::Storage(
                    "duplicate session provenance".into(),
                ));
            }
        }
        store.validate_provenance()?;
        Ok(store)
    }

    fn validate_provenance(&self) -> Result<(), TimelineError> {
        let mut external_sessions = HashSet::new();
        for (session, provenance) in &self.provenance {
            if !external_sessions.insert((provenance.source, &provenance.external_session_id)) {
                return Err(TimelineError::Storage(
                    "external session identity collision".into(),
                ));
            }
            if provenance.external_session_id.is_empty()
                || provenance.external_session_id.trim() != provenance.external_session_id
                || provenance
                    .external_branches
                    .values()
                    .any(|id| id.is_empty() || id.trim() != id)
                || provenance.external_events.values().any(|entry| {
                    entry.external_event_id.is_empty()
                        || entry.external_event_id.trim() != entry.external_event_id
                })
                || provenance
                    .observer_bindings
                    .keys()
                    .any(|id| id.is_empty() || id.trim() != id)
            {
                return Err(TimelineError::Storage(
                    "invalid external provenance identity".into(),
                ));
            }
            let branches = self
                .branches
                .values()
                .filter(|branch| branch.info.session_id == *session)
                .collect::<Vec<_>>();
            if branches.is_empty() {
                return Err(TimelineError::Storage("provenance session missing".into()));
            }
            let root = branches
                .iter()
                .find(|branch| branch.info.parent.is_none())
                .ok_or_else(|| TimelineError::Storage("provenance session root missing".into()))?;
            if !provenance.external_branches.contains_key(&root.info.id.0) {
                return Err(TimelineError::Storage("provenance root not mapped".into()));
            }
            let mut mapped_branches = 0;
            let mut mapped_events = 0;
            let mut branch_sources = HashSet::new();
            for branch in branches {
                if let Some(source) = provenance.external_branches.get(&branch.info.id.0) {
                    mapped_branches += 1;
                    if !branch_sources.insert(source) {
                        return Err(TimelineError::Storage(
                            "duplicate external branch identity".into(),
                        ));
                    }
                }
                for fact in &branch.events {
                    let Some(entry) = provenance.external_events.get(&fact.draft.id.0) else {
                        continue;
                    };
                    mapped_events += 1;
                    let parsed =
                        DateTime::<FixedOffset>::parse_from_rfc3339(&entry.occurred_at_iso8601)
                            .map_err(|_| {
                                TimelineError::Storage("invalid provenance time".into())
                            })?;
                    if parsed.timestamp_micros() != entry.occurred_at_unix_us
                        || entry.occurred_at_unix_us < 0
                        || (entry.occurred_at_unix_us as u64) / 1000
                            != fact.draft.occurred_at_unix_ms
                    {
                        return Err(TimelineError::Storage(
                            "provenance timestamp does not match fact".into(),
                        ));
                    }
                }
            }
            let event_sources = provenance
                .external_events
                .values()
                .map(|entry| &entry.external_event_id)
                .collect::<HashSet<_>>();
            if mapped_branches != provenance.external_branches.len()
                || mapped_events != provenance.external_events.len()
                || event_sources.len() != mapped_events
                || provenance
                    .observer_bindings
                    .values()
                    .collect::<HashSet<_>>()
                    .len()
                    != provenance.observer_bindings.len()
            {
                return Err(TimelineError::Storage(
                    "duplicate external provenance mapping".into(),
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn load_persisted(branches: Vec<Branch>) -> Result<Self, TimelineError> {
        let mut map = HashMap::new();
        let mut roots = HashMap::new();
        for branch in branches {
            let info = branch.info;
            if info.parent.is_none() && roots.insert(info.session_id, info.id).is_some() {
                return Err(TimelineError::Storage("duplicate session root".into()));
            }
            if info.fork_sequence.checked_add(branch.events.len() as u64)
                != Some(info.head_sequence)
            {
                return Err(TimelineError::Storage("invalid branch event count".into()));
            }
            for (index, event) in branch.events.iter().enumerate() {
                if event.sequence != info.fork_sequence + index as u64 + 1
                    || event.session_id != info.session_id
                    || event.branch_id != info.id
                {
                    return Err(TimelineError::Storage(
                        "invalid persisted event identity".into(),
                    ));
                }
            }
            if map.insert(info.id, branch).is_some() {
                return Err(TimelineError::Storage("duplicate branch identity".into()));
            }
        }
        for branch in map.values() {
            let info = branch.info;
            if let Some(parent) = info.parent {
                let parent_info = map
                    .get(&parent)
                    .ok_or_else(|| TimelineError::Storage("missing parent branch".into()))?
                    .info;
                if parent_info.session_id != info.session_id
                    || info.fork_sequence == 0
                    || info.fork_sequence > parent_info.head_sequence
                    || info.checkpoint.is_none()
                {
                    return Err(TimelineError::Storage("invalid branch lineage".into()));
                }
            } else if info.fork_sequence != 0 || info.checkpoint.is_some() {
                return Err(TimelineError::Storage("invalid root branch".into()));
            }
        }
        let store = Self {
            branches: map,
            indexes: HashMap::new(),
            provenance: HashMap::new(),
            owners: HashMap::new(),
            commit_updates: None,
        };
        for info in store.branches.values().map(|branch| branch.info) {
            let mut visited = HashSet::new();
            let mut cursor = Some(info.id);
            while let Some(id) = cursor {
                if !visited.insert(id) {
                    return Err(TimelineError::Storage("cyclic branch lineage".into()));
                }
                cursor = store
                    .branches
                    .get(&id)
                    .and_then(|branch| branch.info.parent);
            }
        }
        store.validate_regenerate_admissions()?;
        Ok(store)
    }

    /// Validate all durable child admissions after loading either SQLite or a
    /// native archive. Old checkpoint/player forks without receipts are valid.
    fn validate_regenerate_admissions(&self) -> Result<(), TimelineError> {
        let mut requests = HashSet::new();
        for branch in self.branches.values() {
            let markers = branch
                .events
                .iter()
                .filter(|fact| fact.draft.kind == EventKind::RegenerateAdmitted)
                .collect::<Vec<_>>();
            if !markers.is_empty() {
                let world = self.world(branch.info.id)?;
                for marker in markers {
                    let receipt = crate::timeline::regenerate_receipt::SameBranchRegenerateReceipt::from_fact(&marker.draft)?;
                    if !requests.insert((branch.info.session_id, receipt.request)) {
                        return Err(TimelineError::Conflict);
                    }
                    let start = usize::try_from(receipt.source_head)
                        .map_err(|_| TimelineError::Conflict)?;
                    let count = usize::from(receipt.forget_operation.is_some()) + 2;
                    if marker.sequence != receipt.source_head + count as u64
                        || world.len() < start + count
                    {
                        return Err(TimelineError::Invalid(
                            "invalid persisted admission sequence",
                        ));
                    }
                    let drafts = world[start..start + count]
                        .iter()
                        .map(|fact| fact.draft.clone())
                        .collect::<Vec<_>>();
                    super::validate_same_branch_admission(
                        branch.info.id,
                        &world[..start],
                        &drafts,
                    )?;
                }
            }
            let Some(parent) = branch.info.parent else {
                continue;
            };
            let Some(marker) = branch.events.first() else {
                return Err(TimelineError::Storage("missing branch marker".into()));
            };
            let Some(receipt) =
                crate::timeline::RegenerateAdmissionReceipt::from_marker(&marker.draft.payload)?
            else {
                continue;
            };
            if marker.draft.kind != EventKind::BranchCreated
                || branch.info.checkpoint != Some(receipt.original_input)
                || marker
                    .draft
                    .payload
                    .get("parent_branch_id")
                    .and_then(Value::as_str)
                    != Some(parent.0.to_string().as_str())
                || marker
                    .draft
                    .payload
                    .get("input_event_id")
                    .and_then(Value::as_str)
                    != Some(receipt.original_input.0.to_string().as_str())
                || marker
                    .draft
                    .payload
                    .get("character_id")
                    .and_then(Value::as_str)
                    != Some(receipt.character.to_string().as_str())
                || !requests.insert((branch.info.session_id, receipt.request))
            {
                return Err(TimelineError::Invalid(
                    "duplicate or invalid regenerate admission marker",
                ));
            }
            receipt.validate(
                self,
                parent,
                branch.info.id,
                receipt.original_input,
                receipt.character,
            )?;
            if self.event(parent, receipt.original_input)?.sequence != branch.info.fork_sequence {
                return Err(TimelineError::Invalid(
                    "regenerate fork does not preserve input anchor",
                ));
            }
        }
        Ok(())
    }

    /// Replay imported receipts through the same domain append validator used
    /// by live writes. Fork markers are canonical synthetic facts, not user
    /// append operations; their shape is checked by the archive boundary.
    pub(crate) fn validate_archive_receipts(branches: &[Branch]) -> Result<(), TimelineError> {
        let world = Self::load_persisted(branches.to_vec())?;
        for branch in branches {
            let prefix = if let Some(parent) = branch.info.parent {
                world
                    .world(parent)?
                    .into_iter()
                    .take_while(|fact| fact.sequence <= branch.info.fork_sequence)
                    .collect::<Vec<_>>()
            } else {
                Vec::new()
            };
            let mut replay = prefix.clone();
            let mut index = WorldIndex::from_facts(&prefix)?;
            let mut head = branch.info.fork_sequence;
            if branch.info.parent.is_some() {
                let marker = branch
                    .events
                    .first()
                    .ok_or(TimelineError::Invalid("missing fork marker"))?;
                index.extend(std::slice::from_ref(marker))?;
                replay.push(marker.clone());
                head += 1;
            }
            let mut receipts = branch.receipts.values().collect::<Vec<_>>();
            receipts.sort_by_key(|receipt| {
                receipt
                    .result
                    .first()
                    .map(|fact| fact.sequence)
                    .unwrap_or(u64::MAX)
            });
            for receipt in receipts {
                let mut state = branch.info;
                state.head_sequence = head;
                super::validate_regenerate_transition(branch.info.id, &replay, &receipt.drafts)?;
                let expected = Self::validate_batch(state, head, &receipt.drafts, &index)?;
                if expected != receipt.result {
                    return Err(TimelineError::Invalid(
                        "imported receipt violates canonical append",
                    ));
                }
                index.extend(&expected)?;
                replay.extend(expected.iter().cloned());
                head += expected.len() as u64;
            }
            if head != branch.info.head_sequence {
                return Err(TimelineError::Invalid("imported branch sequence mismatch"));
            }
        }
        Ok(())
    }

    /// Install a fully validated detached session without partially mutating the
    /// existing store. The caller owns archive-specific semantic validation.
    pub(crate) fn install_archive_branches_with_provenance(
        &mut self,
        incoming: Vec<Branch>,
        provenance: Option<SessionProvenance>,
        owners: Vec<CharacterOwner>,
    ) -> Result<(), TimelineError> {
        if incoming.is_empty() {
            return Err(TimelineError::Invalid("archive has no branches"));
        }
        let imported_session = incoming[0].info.session_id;
        if self
            .branches
            .values()
            .any(|branch| branch.info.session_id == imported_session)
        {
            return Err(TimelineError::Conflict);
        }
        let existing_ids = self
            .branches
            .values()
            .flat_map(|branch| branch.events.iter().map(|fact| fact.draft.id))
            .collect::<HashSet<_>>();
        if incoming
            .iter()
            .flat_map(|branch| branch.events.iter())
            .any(|fact| existing_ids.contains(&fact.draft.id))
        {
            return Err(TimelineError::Conflict);
        }
        let mut candidate = self.persisted_branches();
        candidate.extend(incoming);
        let mut validated = Self::load_persisted(candidate)?;
        validated.provenance = self.provenance.clone();
        validated.owners = self.owners.clone();
        for owner in owners {
            if owner.session() != imported_session {
                return Err(TimelineError::Invalid(
                    "archive actor belongs to another session",
                ));
            }
            validated.bind_owner(owner)?;
        }
        if CharacterId::ALL.into_iter().any(|template| {
            validated
                .owners
                .get(&imported_session)
                .is_none_or(|owners| {
                    !owners
                        .iter()
                        .any(|owner| owner.is_primary() && owner.template() == template)
                })
        }) {
            return Err(TimelineError::Invalid(
                "archive is missing a primary actor for a template",
            ));
        }
        if let Some(provenance) = provenance
            && validated
                .provenance
                .insert(imported_session, provenance)
                .is_some()
        {
            return Err(TimelineError::Conflict);
        }
        validated.validate_provenance()?;
        validated.commit_updates = self.commit_updates.take();
        *self = validated;
        self.publish_commit();
        Ok(())
    }

    pub fn create_session(
        &mut self,
        session_id: SessionId,
        branch_id: BranchId,
    ) -> Result<BranchInfo, TimelineError> {
        if let Some(branch) = self.branches.get(&branch_id) {
            return if branch.info.session_id == session_id && branch.info.parent.is_none() {
                Ok(branch.info)
            } else {
                Err(TimelineError::Conflict)
            };
        }
        if self
            .branches
            .values()
            .any(|branch| branch.info.session_id == session_id)
        {
            return Err(TimelineError::Conflict);
        }
        let info = BranchInfo {
            id: branch_id,
            session_id,
            parent: None,
            fork_sequence: 0,
            head_sequence: 0,
            checkpoint: None,
        };
        self.branches.insert(
            branch_id,
            Branch {
                info,
                events: Vec::new(),
                receipts: HashMap::new(),
            },
        );
        for template in CharacterId::ALL {
            self.ensure_primary_owner(session_id, template)?;
        }
        self.publish_commit();
        Ok(info)
    }

    pub fn branch(&self, id: BranchId) -> Result<BranchInfo, TimelineError> {
        Ok(self.branches.get(&id).ok_or(TimelineError::NotFound)?.info)
    }

    pub fn world(&self, id: BranchId) -> Result<Vec<TimelineFact>, TimelineError> {
        let branch = self.branches.get(&id).ok_or(TimelineError::NotFound)?;
        let mut facts = if let Some(parent) = branch.info.parent {
            self.world(parent)?
                .into_iter()
                .take_while(|fact| fact.sequence <= branch.info.fork_sequence)
                .collect()
        } else {
            Vec::new()
        };
        facts.extend(branch.events.iter().cloned());
        Ok(facts)
    }

    pub fn event(&self, branch_id: BranchId, id: EventId) -> Result<TimelineFact, TimelineError> {
        self.world(branch_id)?
            .into_iter()
            .find(|fact| fact.draft.id == id)
            .ok_or(TimelineError::NotFound)
    }

    pub fn view(
        &self,
        branch_id: BranchId,
        character: CharacterId,
        through: Option<u64>,
    ) -> Result<Vec<KnownEvent>, TimelineError> {
        let info = self.branch(branch_id)?;
        let bound = through.unwrap_or(info.head_sequence);
        if bound > info.head_sequence {
            return Err(TimelineError::Invalid(
                "context position exceeds branch head",
            ));
        }
        let facts = self.world(branch_id)?;
        Ok(character_view(
            &facts
                .into_iter()
                .filter(|fact| fact.sequence <= bound)
                .collect::<Vec<_>>(),
            character,
        ))
    }

    pub fn context_epoch_at(
        &self,
        branch: BranchId,
        character: CharacterId,
        through: Option<u64>,
    ) -> Result<u64, TimelineError> {
        let head = self.branch(branch)?.head_sequence;
        let ceiling = through.unwrap_or(head);
        if ceiling > head {
            return Err(TimelineError::Invalid(
                "context position exceeds branch head",
            ));
        }
        Ok(self
            .world(branch)?
            .iter()
            .filter(|fact| {
                fact.sequence <= ceiling
                    && matches!(
                        fact.draft.kind,
                        EventKind::CharacterContextReset
                            | EventKind::CharacterKnowledgeForgotten
                            | EventKind::CharacterKnowledgeRevealed
                    )
                    && fact.draft.observers.contains(&character)
            })
            .map(|fact| fact.sequence)
            .max()
            .unwrap_or(0))
    }

    pub fn context_epoch(
        &self,
        branch: BranchId,
        character: CharacterId,
    ) -> Result<u64, TimelineError> {
        self.context_epoch_at(branch, character, None)
    }

    pub fn knows(
        &self,
        branch_id: BranchId,
        character: CharacterId,
        event_id: EventId,
        through: Option<u64>,
    ) -> Result<bool, TimelineError> {
        Ok(self
            .view(branch_id, character, through)?
            .iter()
            .any(|known| known.fact.draft.id == event_id))
    }

    pub fn present(
        &self,
        branch_id: BranchId,
    ) -> Result<std::collections::BTreeSet<CharacterId>, TimelineError> {
        Ok(present_characters(&self.world(branch_id)?))
    }

    pub fn append(
        &mut self,
        branch_id: BranchId,
        expected_head: u64,
        key: &str,
        command: Value,
        drafts: Vec<EventDraft>,
    ) -> Result<Vec<TimelineFact>, TimelineError> {
        if key.is_empty() || key.trim() != key {
            return Err(TimelineError::Invalid(
                "operation key must be canonical and nonempty",
            ));
        }
        if !command.is_object() {
            return Err(TimelineError::Invalid(
                "operation command must be an object",
            ));
        }
        let branch = self
            .branches
            .get(&branch_id)
            .ok_or(TimelineError::NotFound)?;
        if let Some(receipt) = branch.receipts.get(key) {
            return if receipt.matches(&command, &drafts) {
                Ok(receipt.result.clone())
            } else {
                Err(TimelineError::Conflict)
            };
        }
        if expected_head != branch.info.head_sequence {
            return Err(TimelineError::ConcurrentWrite);
        }
        if let Some(marker) = drafts
            .iter()
            .find(|draft| draft.kind == EventKind::RegenerateAdmitted)
        {
            let candidate =
                crate::timeline::regenerate_receipt::SameBranchRegenerateReceipt::from_fact(
                    marker,
                )?;
            if self.branches.values()
                .filter(|other| other.info.session_id == branch.info.session_id)
                .any(|other| other.events.iter().any(|fact| {
                    if fact.draft.kind == EventKind::RegenerateAdmitted {
                        crate::timeline::regenerate_receipt::SameBranchRegenerateReceipt::from_fact(&fact.draft)
                            .is_ok_and(|receipt| receipt.request == candidate.request)
                    } else if fact.draft.kind == EventKind::BranchCreated {
                        crate::timeline::RegenerateAdmissionReceipt::from_marker(&fact.draft.payload)
                            .ok().flatten().is_some_and(|receipt| receipt.request == candidate.request)
                    } else { false }
                })) {
                return Err(TimelineError::Conflict);
            }
        }
        if drafts.iter().any(|draft| {
            matches!(
                draft.kind,
                EventKind::RegenerateAdmitted
                    | EventKind::RegenerateAbandoned
                    | EventKind::RegenerateMayHaveDispatched
            ) || (draft.kind == EventKind::CharacterMessage
                && draft.payload.contains_key("request_id"))
        }) {
            let world = self.world(branch_id)?;
            super::validate_regenerate_transition(branch_id, &world, &drafts)?;
        }
        if !self.indexes.contains_key(&branch_id) {
            let world = self.world(branch_id)?;
            self.indexes
                .insert(branch_id, WorldIndex::from_facts(&world)?);
        }
        let index = self
            .indexes
            .get(&branch_id)
            .expect("branch index initialized");
        let result = Self::validate_batch(branch.info, expected_head, &drafts, index)?;
        let sequence = expected_head + result.len() as u64;
        let branch = self
            .branches
            .get_mut(&branch_id)
            .ok_or(TimelineError::NotFound)?;
        branch.info.head_sequence = sequence;
        branch.events.extend(result.iter().cloned());
        branch.receipts.insert(
            key.to_string(),
            Receipt::new(command, drafts, result.clone()),
        );
        self.indexes
            .get_mut(&branch_id)
            .expect("branch index initialized")
            .extend(&result)?;
        self.publish_commit();
        Ok(result)
    }

    /// The only semantic append validator. Both in-memory and storage-backed
    /// repositories provide a read-only index over the same visible branch world.
    pub(crate) fn validate_batch(
        branch: BranchInfo,
        expected_head: u64,
        drafts: &[EventDraft],
        base: &dyn WorldLookup,
    ) -> Result<Vec<TimelineFact>, TimelineError> {
        if branch.head_sequence != expected_head {
            return Err(TimelineError::ConcurrentWrite);
        }
        let mut pending = AppendIndex::new(base);
        let mut result = Vec::with_capacity(drafts.len());
        let mut sequence = expected_head;
        for draft in drafts {
            Self::validate(&pending, draft)?;
            pending.validate_effect(draft)?;
            sequence = sequence
                .checked_add(1)
                .ok_or(TimelineError::Invalid("sequence overflow"))?;
            let fact = TimelineFact {
                session_id: branch.session_id,
                branch_id: branch.id,
                sequence,
                draft: draft.clone(),
            };
            pending.record(&fact);
            result.push(fact);
        }
        pending.validate_final_effects()?;
        Ok(result)
    }

    pub fn fork(
        &mut self,
        branch_id: BranchId,
        checkpoint_id: EventId,
        child_id: BranchId,
    ) -> Result<BranchInfo, TimelineError> {
        self.fork_at(branch_id, checkpoint_id, child_id, None, None)
    }

    /// An immutable prefix that ends at the original player event, not at a
    /// synthetic checkpoint and never at an accepted assistant message.
    pub(crate) fn fork_at_regenerate_input(
        &mut self,
        branch_id: BranchId,
        input: EventId,
        character: CharacterId,
        child_id: BranchId,
        receipt: &crate::timeline::RegenerateAdmissionReceipt,
    ) -> Result<BranchInfo, TimelineError> {
        self.fork_at(branch_id, input, child_id, Some(character), Some(receipt))
    }

    pub fn fork_at_player_input(
        &mut self,
        branch_id: BranchId,
        input: EventId,
        character: CharacterId,
        child_id: BranchId,
    ) -> Result<BranchInfo, TimelineError> {
        self.fork_at(branch_id, input, child_id, Some(character), None)
    }

    fn fork_at(
        &mut self,
        branch_id: BranchId,
        anchor_id: EventId,
        child_id: BranchId,
        player_recipient: Option<CharacterId>,
        admission: Option<&crate::timeline::RegenerateAdmissionReceipt>,
    ) -> Result<BranchInfo, TimelineError> {
        if let Some(existing) = self.branches.get(&child_id) {
            return if player_recipient.is_none()
                && existing.info.parent == Some(branch_id)
                && existing.info.checkpoint == Some(anchor_id)
                && existing
                    .events
                    .first()
                    .is_some_and(|fact| fact.draft.payload.contains_key("checkpoint_id"))
            {
                Ok(existing.info)
            } else {
                Err(TimelineError::Conflict)
            };
        }
        let parent = self.branch(branch_id)?;
        let anchor = self.event(branch_id, anchor_id)?;
        let mut payload = Map::new();
        payload.insert(
            "parent_branch_id".into(),
            Value::String(branch_id.0.to_string()),
        );
        match player_recipient {
            None => {
                if anchor.draft.kind != EventKind::Checkpoint {
                    return Err(TimelineError::Invalid("fork requires a checkpoint"));
                }
                payload.insert(
                    "checkpoint_id".into(),
                    Value::String(anchor_id.0.to_string()),
                );
            }
            Some(character) => {
                if anchor.draft.kind != EventKind::PlayerMessage
                    || anchor.draft.actor.as_deref() != Some("player")
                    || !anchor.draft.observers.contains(&character)
                {
                    return Err(TimelineError::Invalid(
                        "fork requires an addressed player input",
                    ));
                }
                let mut projection = CharacterMessageProjection::new(character);
                for known in self.view(branch_id, character, None)? {
                    projection.observe(&known);
                }
                if !projection
                    .messages()
                    .iter()
                    .any(|message| message.event_id == anchor_id)
                {
                    return Err(TimelineError::Invalid(
                        "player input is not currently visible",
                    ));
                }
                payload.insert(
                    "input_event_id".into(),
                    Value::String(anchor_id.0.to_string()),
                );
                payload.insert("character_id".into(), Value::String(character.to_string()));
            }
        }
        if let Some(receipt) = admission {
            let recipient = player_recipient.ok_or(TimelineError::Invalid(
                "regenerate admission requires player input",
            ))?;
            receipt.validate(self, branch_id, child_id, anchor_id, recipient)?;
            for existing in self.branches.values() {
                if let Some(marker) = existing.events.first()
                    && crate::timeline::RegenerateAdmissionReceipt::from_marker(
                        &marker.draft.payload,
                    )?
                    .is_some_and(|previous| previous.request == receipt.request)
                {
                    return Err(TimelineError::Conflict);
                }
            }
            payload.insert(
                crate::timeline::RegenerateAdmissionReceipt::KEY.into(),
                serde_json::to_value(receipt)
                    .map_err(|_| TimelineError::Invalid("invalid regenerate receipt encoding"))?,
            );
        }
        let marker_sequence = anchor
            .sequence
            .checked_add(1)
            .ok_or(TimelineError::Invalid("sequence overflow"))?;
        let mut marker = EventDraft::new(EventKind::BranchCreated);
        marker.payload = payload;
        let info = BranchInfo {
            id: child_id,
            session_id: parent.session_id,
            parent: Some(branch_id),
            fork_sequence: anchor.sequence,
            head_sequence: marker_sequence,
            // Historical storage column name; the event is a typed input anchor
            // when the marker carries input_event_id rather than checkpoint_id.
            checkpoint: Some(anchor_id),
        };
        let fact = TimelineFact {
            session_id: parent.session_id,
            branch_id: child_id,
            sequence: marker_sequence,
            draft: marker,
        };
        self.branches.insert(
            child_id,
            Branch {
                info,
                events: vec![fact],
                receipts: HashMap::new(),
            },
        );
        self.publish_commit();
        Ok(info)
    }

    fn validate(index: &AppendIndex<'_>, draft: &EventDraft) -> Result<(), TimelineError> {
        if draft
            .actor
            .as_deref()
            .is_some_and(|actor| actor.trim() != actor || actor.is_empty())
        {
            return Err(TimelineError::Invalid("invalid actor identity"));
        }
        if draft.schema_version != 1 {
            return Err(TimelineError::Invalid("unsupported event schema version"));
        }
        if index.kind(draft.id)?.is_some() {
            return Err(TimelineError::Conflict);
        }
        if let Some(ref external) = draft.external_message_id {
            if external.is_empty() || external.trim() != external {
                return Err(TimelineError::Invalid("invalid external message identity"));
            }
            if index.has_external(external)? {
                return Err(TimelineError::Conflict);
            }
        }
        if matches!(
            draft.kind,
            EventKind::PlayerMessage
                | EventKind::CharacterMessage
                | EventKind::CharacterObservation
        ) && draft.actor.is_none()
        {
            return Err(TimelineError::Invalid("message requires an author"));
        }
        if matches!(
            draft.kind,
            EventKind::CharacterMessage | EventKind::CharacterObservation
        ) && !draft
            .actor
            .as_deref()
            .and_then(CharacterId::parse)
            .is_some_and(|actor| draft.observers.contains(&actor))
        {
            return Err(TimelineError::Invalid(
                "character must know its own message",
            ));
        }
        if matches!(
            draft.kind,
            EventKind::CharacterJoined | EventKind::CharacterLeft
        ) && !draft
            .actor
            .as_deref()
            .and_then(CharacterId::parse)
            .is_some_and(|actor| draft.observers.contains(&actor))
        {
            return Err(TimelineError::Invalid("presence change requires witness"));
        }
        if matches!(draft.kind, EventKind::CharacterContextReset) && draft.observers.is_empty() {
            return Err(TimelineError::Invalid("context reset requires an observer"));
        }
        if matches!(
            draft.kind,
            EventKind::CharacterKnowledgeForgotten | EventKind::CharacterKnowledgeRevealed
        ) {
            if draft.observers.len() != 1
                || draft.actor.is_some()
                || !draft.links.is_empty()
                || draft.external_message_id.is_some()
                || draft.payload.len() != 1
            {
                return Err(TimelineError::Invalid(
                    "knowledge control must be private and system-owned",
                ));
            }
            let targets = super::knowledge::knowledge_targets(&draft.payload)
                .filter(|ids| !ids.is_empty())
                .ok_or(TimelineError::Invalid("knowledge control needs event_ids"))?;
            let mut unique = HashSet::new();
            for id in targets {
                if !unique.insert(id) {
                    return Err(TimelineError::Invalid("duplicate knowledge target"));
                }
                if index.kind(id)?.is_none() {
                    return Err(TimelineError::NotFound);
                }
                if draft.kind == EventKind::CharacterKnowledgeForgotten
                    && !index.knows(*draft.observers.iter().next().expect("one observer"), id)?
                {
                    return Err(TimelineError::Invalid("cannot forget unknown event"));
                }
            }
        }
        if draft.kind == EventKind::Checkpoint
            && !draft.payload.get("snapshot").is_some_and(Value::is_object)
        {
            return Err(TimelineError::Invalid(
                "checkpoint requires a snapshot object",
            ));
        }
        if draft.kind == EventKind::RegenerateAdmitted {
            crate::timeline::regenerate_receipt::SameBranchRegenerateReceipt::from_fact(draft)?;
        }
        if draft.kind == EventKind::BranchCreated {
            return Err(TimelineError::Invalid("branch markers are created by fork"));
        }
        if matches!(
            draft.kind,
            EventKind::MessageHidden | EventKind::MessageRevised | EventKind::MessageRestored
        ) {
            if draft.observers.is_empty() {
                return Err(TimelineError::Invalid(
                    "presentation change requires recipients",
                ));
            }
            let ids: Vec<EventId> = if draft.kind == EventKind::MessageHidden {
                draft
                    .payload
                    .get("event_ids")
                    .and_then(Value::as_array)
                    .filter(|ids| !ids.is_empty())
                    .ok_or(TimelineError::Invalid("hidden messages require targets"))?
                    .iter()
                    .map(parse_event_id)
                    .collect::<Result<_, _>>()?
            } else {
                vec![parse_event_id(draft.payload.get("event_id").ok_or(
                    TimelineError::Invalid("presentation change requires event_id"),
                )?)?]
            };
            for id in ids {
                let target = index.kind(id)?.ok_or(TimelineError::NotFound)?;
                if !matches!(
                    target,
                    EventKind::PlayerMessage
                        | EventKind::CharacterMessage
                        | EventKind::CharacterObservation
                        | EventKind::SessionNote
                ) || draft
                    .observers
                    .iter()
                    .try_fold(false, |missing, &observer| {
                        Ok::<_, TimelineError>(missing || !index.knows(observer, id)?)
                    })?
                {
                    return Err(TimelineError::Invalid("cannot modify unknown message"));
                }
                if draft.kind == EventKind::MessageRevised {
                    if draft.payload.contains_key("content") {
                        return Err(TimelineError::Invalid(
                            "revision must use only nested message content",
                        ));
                    }
                    let replacement = draft
                        .payload
                        .get("message")
                        .and_then(Value::as_object)
                        .filter(|message| message.contains_key("content"))
                        .ok_or(TimelineError::Invalid(
                            "revision requires replacement content",
                        ))?;
                    for forbidden in [
                        "role",
                        "speaker",
                        "sender",
                        "timeline_event_id",
                        "timeline_sequence",
                        "timeline_learned_at",
                        "_history_row_id",
                        "time",
                        "message_id",
                    ] {
                        if replacement.contains_key(forbidden) {
                            return Err(TimelineError::Invalid(
                                "revision cannot replace message identity",
                            ));
                        }
                    }
                }
            }
        }
        let mut relations = HashSet::new();
        let mut reply = false;
        let mut react = false;
        for link in &draft.links {
            if !relations.insert((link.relation, link.event_id)) {
                return Err(TimelineError::Invalid("duplicate causal link"));
            }
            let target = index.kind(link.event_id)?.ok_or(TimelineError::NotFound)?;
            match link.relation {
                CausalRelation::ReplyTo | CausalRelation::ReactTo => {
                    let actor_knows = match draft.actor.as_deref().and_then(CharacterId::parse) {
                        Some(actor) => index.knows(actor, link.event_id)?,
                        None => false,
                    };
                    if draft.kind != EventKind::CharacterMessage || !actor_knows {
                        return Err(TimelineError::Invalid(
                            "response target is not known to actor",
                        ));
                    }
                    if link.relation == CausalRelation::ReplyTo {
                        if !target.is_message() {
                            return Err(TimelineError::Invalid("reply target must be a message"));
                        }
                        reply = true;
                    } else {
                        react = true;
                    }
                }
                CausalRelation::CausedBy => {}
            }
        }
        if reply && react {
            return Err(TimelineError::Invalid(
                "turn cannot reply and react together",
            ));
        }
        for relation in [CausalRelation::ReplyTo, CausalRelation::ReactTo] {
            if draft
                .links
                .iter()
                .filter(|link| link.relation == relation)
                .count()
                > 1
            {
                return Err(TimelineError::Invalid("multiple causal targets"));
            }
        }
        Ok(())
    }
}

fn parse_event_id(value: &Value) -> Result<EventId, TimelineError> {
    let value = value
        .as_str()
        .ok_or(TimelineError::Invalid("event identity must be a string"))?;
    let id = uuid::Uuid::parse_str(value)
        .map_err(|_| TimelineError::Invalid("invalid event identity"))?;
    Ok(EventId(id))
}
