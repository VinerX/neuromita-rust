use super::inspection::{EventInspection, EventTarget};
use serde_json::Value;
use uuid::Uuid;

use crate::identity::{CharacterId, EventId};

use super::{
    AppendGuard, BranchId, BranchInfo, CharacterOwner, EventDraft, KnownEvent, RequestEvidence,
    SessionId, TimelineError, TimelineFact, TimelineStore,
};

/// Semantic timeline operations; SQLite and future CFMD must obey identical laws.
/// Database revisions must never substitute for explicit branch heads.
pub trait TimelineRepository {
    fn inspect_events(
        &self,
        _character: CharacterId,
        _active: BranchId,
        _requested: Option<EventTarget>,
    ) -> Result<EventInspection, TimelineError> {
        Err(TimelineError::Conflict)
    }

    /// Only a repository restricted to one exact instance may supply this binding.
    fn instance_binding(&self) -> Option<(CharacterOwner, &str, u64)> {
        None
    }

    fn create_session(
        &mut self,
        session: SessionId,
        root: BranchId,
    ) -> Result<BranchInfo, TimelineError>;
    fn owners(&self, session: SessionId) -> Result<Vec<CharacterOwner>, TimelineError>;
    fn bind_owner(&mut self, owner: CharacterOwner) -> Result<(), TimelineError>;
    fn ensure_primary_owner(
        &mut self,
        session: SessionId,
        template: CharacterId,
    ) -> Result<CharacterOwner, TimelineError>;
    fn branch(&self, id: BranchId) -> Result<BranchInfo, TimelineError>;
    fn world(&self, id: BranchId) -> Result<Vec<TimelineFact>, TimelineError>;
    /// Discover only fork markers for one session and recipient. Does not
    /// enumerate unrelated events or grant execution/replay permission.
    fn regenerate_admission_branches(
        &self,
        session: SessionId,
        character: CharacterId,
    ) -> Result<Vec<BranchId>, TimelineError>;
    /// Ordered keyset enumeration. SQLite overrides this to bound source reads;
    /// transient storage has no independent writers and filters its own branches.
    fn regenerate_admission_branches_page(
        &self,
        session: SessionId,
        character: CharacterId,
        after: Option<BranchId>,
        limit: usize,
    ) -> Result<Vec<BranchId>, TimelineError> {
        Ok(self
            .regenerate_admission_branches(session, character)?
            .into_iter()
            .filter(|branch| after.is_none_or(|previous| branch.0 > previous.0))
            .take(limit)
            .collect())
    }
    /// A duplicate in a later page must invalidate the earlier page too.
    /// The persistent repository implements this via an indexed request lookup.
    fn regenerate_admission_request_duplicate(
        &self,
        session: SessionId,
        child: BranchId,
        request: Uuid,
    ) -> Result<bool, TimelineError> {
        for character in CharacterId::ALL {
            for candidate in self.regenerate_admission_branches(session, character)? {
                if candidate == child {
                    continue;
                }
                let info = self.branch(candidate)?;
                let marker = self
                    .read(
                        candidate,
                        info.fork_sequence,
                        Some(info.fork_sequence + 1),
                        1,
                        None,
                    )?
                    .into_iter()
                    .next()
                    .ok_or(TimelineError::NotFound)?;
                if let Some(receipt) =
                    crate::timeline::RegenerateAdmissionReceipt::from_marker(&marker.draft.payload)?
                    && receipt.request.0 == request
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
    /// Read only local facts for the admitted request on its child branch.
    /// A Regenerate RequestId is minted before the child fork and can never
    /// occur in the inherited parent prefix. This is evidence, not a replay permit.
    fn regenerate_request_facts(
        &self,
        branch: BranchId,
        request: Uuid,
    ) -> Result<Vec<TimelineFact>, TimelineError> {
        self.branch(branch)?;
        Ok(self
            .world(branch)?
            .into_iter()
            .filter(|fact| {
                fact.branch_id == branch
                    && fact
                        .draft
                        .payload
                        .get("request_id")
                        .and_then(Value::as_str)
                        .and_then(|id| Uuid::parse_str(id).ok())
                        == Some(request)
            })
            .collect())
    }
    /// A monotonic fence for consistent cross-owner read-only enumeration.
    /// Transient stores have no independent writer.
    fn enumeration_revision(&self) -> Result<Option<u64>, TimelineError> {
        Ok(None)
    }
    fn event(&self, branch: BranchId, id: EventId) -> Result<TimelineFact, TimelineError>;
    /// Reconcile an uncertain request after restart using committed source facts.
    /// None means no accepted reply in this branch prefix, not that the request
    /// failed or was cancelled. This does not restore in-memory request status.
    fn accepted_reply_at(
        &self,
        branch: BranchId,
        character: CharacterId,
        request: Uuid,
        through: Option<u64>,
    ) -> Result<Option<TimelineFact>, TimelineError> {
        let info = self.branch(branch)?;
        let bound = through.unwrap_or(info.head_sequence);
        if bound > info.head_sequence {
            return Err(TimelineError::Invalid(
                "context position exceeds branch head",
            ));
        }
        let mut accepted = None;
        for fact in self.world(branch)? {
            if fact.sequence > bound {
                break;
            }
            if super::accepted_reply_request(&fact, character) == Some(request) {
                if accepted.is_some() {
                    return Err(TimelineError::Conflict);
                }
                accepted = Some(fact);
            }
        }
        Ok(accepted)
    }
    /// Inspect canonical evidence without claiming the request is still running.
    /// An absent record does not establish cancellation, failure or non-admission.
    fn request_evidence_at(
        &self,
        branch: BranchId,
        character: CharacterId,
        request: Uuid,
        through: Option<u64>,
    ) -> Result<RequestEvidence, TimelineError> {
        let info = self.branch(branch)?;
        let bound = through.unwrap_or(info.head_sequence);
        if bound > info.head_sequence {
            return Err(TimelineError::Invalid(
                "context position exceeds branch head",
            ));
        }
        let facts = self.world(branch)?;
        super::request_evidence::request_evidence(
            facts.iter().take_while(|fact| fact.sequence <= bound),
            character,
            request,
        )
    }
    /// Recover an admitted request identity from an input/event identity known
    /// before submission. Only canonical PlayerMessage/ProactiveOpportunity
    /// events carrying a RequestId qualify; no process-local state is inferred.
    fn request_evidence_for_input_at(
        &self,
        branch: BranchId,
        character: CharacterId,
        input: EventId,
        through: Option<u64>,
    ) -> Result<Option<(Uuid, RequestEvidence)>, TimelineError> {
        let info = self.branch(branch)?;
        let bound = through.unwrap_or(info.head_sequence);
        if bound > info.head_sequence {
            return Err(TimelineError::Invalid(
                "context position exceeds branch head",
            ));
        }
        let fact = match self.event(branch, input) {
            Ok(fact) if fact.sequence <= bound => fact,
            Ok(_) | Err(TimelineError::NotFound) => return Ok(None),
            Err(error) => return Err(error),
        };
        let addressed = match fact.draft.kind {
            super::EventKind::PlayerMessage => {
                fact.draft.actor.as_deref() == Some("player")
                    && fact.draft.observers.contains(&character)
            }
            super::EventKind::ProactiveOpportunity => {
                fact.draft.actor.as_deref().and_then(CharacterId::parse) == Some(character)
                    && fact.draft.observers.contains(&character)
            }
            _ => false,
        };
        if !addressed {
            return Ok(None);
        }
        let Some(request) = fact
            .draft
            .payload
            .get("request_id")
            .and_then(Value::as_str)
            .and_then(|value| Uuid::parse_str(value).ok())
        else {
            return Ok(None);
        };
        let evidence = self.request_evidence_at(branch, character, request, Some(bound))?;
        Ok(Some((request, evidence)))
    }
    /// Stable ascending page of direct facts; observer filters direct witnesses,
    /// not derived knowledge or later disclosures.
    fn read(
        &self,
        branch: BranchId,
        after: u64,
        through: Option<u64>,
        limit: usize,
        observer: Option<CharacterId>,
    ) -> Result<Vec<TimelineFact>, TimelineError> {
        if limit == 0 {
            return Err(TimelineError::Invalid("read limit must be positive"));
        }
        let head = self.branch(branch)?.head_sequence;
        let ceiling = through.unwrap_or(head);
        if ceiling > head {
            return Err(TimelineError::Invalid("read position exceeds branch head"));
        }
        Ok(self
            .world(branch)?
            .into_iter()
            .filter(|fact| {
                fact.sequence > after
                    && fact.sequence <= ceiling
                    && observer.is_none_or(|id| fact.draft.observers.contains(&id))
            })
            .take(limit)
            .collect())
    }
    fn append(
        &mut self,
        branch: BranchId,
        expected_head: u64,
        key: &str,
        command: Value,
        drafts: Vec<EventDraft>,
    ) -> Result<Vec<TimelineFact>, TimelineError>;
    /// Append only when the supplied selection and optional turn context remain valid.
    /// Persistent implementations must validate all preconditions atomically with writes.
    fn append_guarded(
        &mut self,
        branch: BranchId,
        expected_head: u64,
        key: &str,
        command: Value,
        drafts: Vec<EventDraft>,
        guard: AppendGuard,
    ) -> Result<Vec<TimelineFact>, TimelineError>;
    /// Administrative edits must never run with game-turn authority.
    /// Repositories without Sandbox support deny maintenance by default.
    fn append_sandbox(
        &mut self,
        _branch: BranchId,
        _expected_head: u64,
        _key: &str,
        _command: Value,
        _drafts: Vec<EventDraft>,
        _guard: AppendGuard,
    ) -> Result<Vec<TimelineFact>, TimelineError> {
        Err(TimelineError::Conflict)
    }
    fn context_epoch_at(
        &self,
        branch: BranchId,
        character: CharacterId,
        through: Option<u64>,
    ) -> Result<u64, TimelineError>;
    fn context_epoch(
        &self,
        branch: BranchId,
        character: CharacterId,
    ) -> Result<u64, TimelineError> {
        self.context_epoch_at(branch, character, None)
    }
    fn fork(
        &mut self,
        parent: BranchId,
        checkpoint: EventId,
        child: BranchId,
    ) -> Result<BranchInfo, TimelineError>;
    fn fork_at_player_input(
        &mut self,
        parent: BranchId,
        input: EventId,
        character: CharacterId,
        child: BranchId,
    ) -> Result<BranchInfo, TimelineError>;
    fn fork_at_regenerate_input(
        &mut self,
        parent: BranchId,
        input: EventId,
        character: CharacterId,
        child: BranchId,
        receipt: &crate::timeline::RegenerateAdmissionReceipt,
    ) -> Result<BranchInfo, TimelineError>;
    fn view(
        &self,
        branch: BranchId,
        character: CharacterId,
        through: Option<u64>,
    ) -> Result<Vec<KnownEvent>, TimelineError>;
    fn knows(
        &self,
        branch: BranchId,
        character: CharacterId,
        event: EventId,
        through: Option<u64>,
    ) -> Result<bool, TimelineError>;
}

impl TimelineRepository for TimelineStore {
    fn inspect_events(
        &self,
        character: CharacterId,
        active: BranchId,
        requested: Option<EventTarget>,
    ) -> Result<EventInspection, TimelineError> {
        use super::inspection::{EventCatalog, EventSource};
        let sources = self
            .inspection_branches()
            .filter_map(|b| {
                let owner = self
                    .owners(b.session_id)
                    .iter()
                    .copied()
                    .find(|o| o.is_primary() && o.template() == character)?;
                Some(EventSource {
                    target: EventTarget {
                        branch: b.id,
                        owner,
                        epoch: None,
                    },
                    through: b.head_sequence,
                    hardcore: false,
                })
            })
            .collect();
        let catalog = EventCatalog::resolve(sources, active, requested)?;
        let facts = self.world(catalog.selected.target.branch)?;
        let events = super::character_view(&facts, character);
        let checkpoints = facts
            .iter()
            .rev()
            .take_while(|fact| {
                !(fact.draft.kind == super::EventKind::CharacterContextReset
                    && fact.draft.observers.contains(&character))
            })
            .filter(|fact| {
                fact.draft.kind == super::EventKind::Checkpoint && fact.draft.observers.is_empty()
            })
            .map(|fact| super::inspection::CheckpointMarker {
                event: fact.draft.id,
                branch: fact.branch_id,
                sequence: fact.sequence,
            })
            .collect();
        Ok(EventInspection {
            catalog,
            events,
            checkpoints,
        })
    }

    fn create_session(
        &mut self,
        session: SessionId,
        root: BranchId,
    ) -> Result<BranchInfo, TimelineError> {
        TimelineStore::create_session(self, session, root)
    }
    fn owners(&self, session: SessionId) -> Result<Vec<CharacterOwner>, TimelineError> {
        Ok(TimelineStore::owners(self, session).to_vec())
    }
    fn bind_owner(&mut self, owner: CharacterOwner) -> Result<(), TimelineError> {
        TimelineStore::bind_owner(self, owner)
    }
    fn ensure_primary_owner(
        &mut self,
        session: SessionId,
        template: CharacterId,
    ) -> Result<CharacterOwner, TimelineError> {
        TimelineStore::ensure_primary_owner(self, session, template)
    }
    fn branch(&self, id: BranchId) -> Result<BranchInfo, TimelineError> {
        TimelineStore::branch(self, id)
    }
    fn world(&self, id: BranchId) -> Result<Vec<TimelineFact>, TimelineError> {
        TimelineStore::world(self, id)
    }
    fn regenerate_admission_branches(
        &self,
        session: SessionId,
        character: CharacterId,
    ) -> Result<Vec<BranchId>, TimelineError> {
        let mut result = Vec::new();
        for branch in self.persisted_branches() {
            if branch.info.session_id != session || branch.info.parent.is_none() {
                continue;
            }
            let marker = branch.events.first().ok_or(TimelineError::NotFound)?;
            if marker.draft.kind != super::EventKind::BranchCreated {
                return Err(TimelineError::Invalid("invalid fork marker"));
            }
            if let Some(receipt) =
                crate::timeline::RegenerateAdmissionReceipt::from_marker(&marker.draft.payload)?
                && receipt.character == character
            {
                result.push(branch.info.id);
            }
        }
        result.sort_by_key(|branch| branch.0);
        Ok(result)
    }
    fn event(&self, branch: BranchId, id: EventId) -> Result<TimelineFact, TimelineError> {
        TimelineStore::event(self, branch, id)
    }
    fn append(
        &mut self,
        branch: BranchId,
        expected_head: u64,
        key: &str,
        command: Value,
        drafts: Vec<EventDraft>,
    ) -> Result<Vec<TimelineFact>, TimelineError> {
        TimelineStore::append(self, branch, expected_head, key, command, drafts)
    }
    fn append_sandbox(
        &mut self,
        branch: BranchId,
        expected_head: u64,
        key: &str,
        command: Value,
        drafts: Vec<EventDraft>,
        guard: AppendGuard,
    ) -> Result<Vec<TimelineFact>, TimelineError> {
        self.append_guarded(branch, expected_head, key, command, drafts, guard)
    }
    fn append_guarded(
        &mut self,
        branch: BranchId,
        expected_head: u64,
        key: &str,
        command: Value,
        drafts: Vec<EventDraft>,
        guard: AppendGuard,
    ) -> Result<Vec<TimelineFact>, TimelineError> {
        if let Some((character, epoch, trigger)) = guard.context {
            if TimelineStore::context_epoch(self, branch, character)? != epoch {
                return Err(TimelineError::ConcurrentWrite);
            }
            if let Some(event) = trigger
                && !TimelineStore::knows(self, branch, character, event, None)?
            {
                return Err(TimelineError::ConcurrentWrite);
            }
        }
        if let Some((character, expected_revision)) = guard.accepted_reply_revision {
            let facts = TimelineStore::world(self, branch)?;
            if super::accepted_reply_count(&facts, character)? != expected_revision {
                return Err(TimelineError::ConcurrentWrite);
            }
        }
        TimelineStore::append(self, branch, expected_head, key, command, drafts)
    }
    fn context_epoch_at(
        &self,
        branch: BranchId,
        character: CharacterId,
        through: Option<u64>,
    ) -> Result<u64, TimelineError> {
        TimelineStore::context_epoch_at(self, branch, character, through)
    }
    fn fork(
        &mut self,
        parent: BranchId,
        checkpoint: EventId,
        child: BranchId,
    ) -> Result<BranchInfo, TimelineError> {
        TimelineStore::fork(self, parent, checkpoint, child)
    }
    fn fork_at_player_input(
        &mut self,
        parent: BranchId,
        input: EventId,
        character: CharacterId,
        child: BranchId,
    ) -> Result<BranchInfo, TimelineError> {
        TimelineStore::fork_at_player_input(self, parent, input, character, child)
    }
    fn fork_at_regenerate_input(
        &mut self,
        parent: BranchId,
        input: EventId,
        character: CharacterId,
        child: BranchId,
        receipt: &crate::timeline::RegenerateAdmissionReceipt,
    ) -> Result<BranchInfo, TimelineError> {
        TimelineStore::fork_at_regenerate_input(self, parent, input, character, child, receipt)
    }
    fn view(
        &self,
        branch: BranchId,
        character: CharacterId,
        through: Option<u64>,
    ) -> Result<Vec<KnownEvent>, TimelineError> {
        TimelineStore::view(self, branch, character, through)
    }
    fn knows(
        &self,
        branch: BranchId,
        character: CharacterId,
        event: EventId,
        through: Option<u64>,
    ) -> Result<bool, TimelineError> {
        TimelineStore::knows(self, branch, character, event, through)
    }
}
