use super::*;
use crate::identity::EventId;
use crate::timeline::domain::{AppendGuard, BranchInfo, KnownEvent, TimelineRepository};
use crate::timeline::{RegenerateAdmissionReceipt, TimelineSelection};

struct PrivateRepository {
    db: SqliteTimelineRepository,
    scope: HardcoreTurnScope,
    owner: CharacterOwner,
    selection: TimelineSelection,
    snapshot: TimelineStore,
}

type ScopedStore = (CharacterOwner, Box<dyn TimelineRepository + Send>);

impl SqliteTimelineRepository {
    pub(in crate::timeline) fn private_actor_repository(
        &self,
        character: CharacterId,
        scope: Option<&HardcoreTurnScope>,
        session: SessionId,
        selection: TimelineSelection,
    ) -> Result<Option<ScopedStore>, TimelineError> {
        if scope.is_some() {
            self.require_main()?;
        }
        self.read_snapshot(|db| {
            if self.write_selection(db, super::super::super::WriteScope::Gameplay)?
                != Some(selection)
                || super::super::branch_info(db, selection.branch_id)?.session_id != session
            {
                return Err(TimelineError::ConcurrentWrite);
            }
            let Some(scope) = scope else {
                if super::super::hardcore_run(db, session)?.is_some() {
                    return Err(invalid("Hardcore permits only exact in-game dialogue"));
                }
                return Ok(None);
            };
            let b = resolve(db, character, scope)?;
            if b.owner.is_primary() {
                return Ok(None);
            }
            let private: Box<dyn TimelineRepository + Send> = Box::new(PrivateRepository {
                db: self.clone(),
                scope: scope.clone(),
                owner: b.owner,
                selection,
                snapshot: load(db, scope.branch_id, &b)?,
            });
            Ok(Some((b.owner, private)))
        })
    }
}

impl PrivateRepository {
    fn check(&self, db: &Connection) -> Result<Binding, TimelineError> {
        let b = resolve(db, self.scope.character_id, &self.scope)?;
        if b.owner != self.owner
            || current_selection(db)? != self.selection
            || b.head != self.snapshot.branch(self.scope.branch_id)?.head_sequence
        {
            return Err(TimelineError::ConcurrentWrite);
        }
        Ok(b)
    }

    fn validate(&self, character: CharacterId) -> Result<(), TimelineError> {
        if self.owner.template() != character {
            return Err(TimelineError::Conflict);
        }
        self.db.read_snapshot(|db| self.check(db).map(|_| ()))
    }
}

impl TimelineRepository for PrivateRepository {
    fn instance_binding(&self) -> Option<(CharacterOwner, &str, u64)> {
        Some((self.owner, &self.scope.actor_instance_id, self.scope.epoch))
    }

    fn owners(&self, session: SessionId) -> Result<Vec<CharacterOwner>, TimelineError> {
        if session != self.owner.session() {
            return Err(TimelineError::Conflict);
        }
        Ok(vec![self.owner])
    }

    // Metadata remains available to infallible anchor() even after invalidation.
    fn branch(&self, id: BranchId) -> Result<BranchInfo, TimelineError> {
        self.snapshot.branch(id)
    }
    fn world(&self, branch: BranchId) -> Result<Vec<TimelineFact>, TimelineError> {
        self.snapshot.world(branch)
    }
    fn event(&self, branch: BranchId, id: EventId) -> Result<TimelineFact, TimelineError> {
        self.validate(self.owner.template())?;
        self.snapshot.event(branch, id)
    }
    fn view(
        &self,
        branch: BranchId,
        character: CharacterId,
        through: Option<u64>,
    ) -> Result<Vec<KnownEvent>, TimelineError> {
        self.validate(character)?;
        self.snapshot.view(branch, character, through)
    }
    fn knows(
        &self,
        branch: BranchId,
        character: CharacterId,
        event: EventId,
        through: Option<u64>,
    ) -> Result<bool, TimelineError> {
        self.validate(character)?;
        self.snapshot.knows(branch, character, event, through)
    }
    fn context_epoch_at(
        &self,
        branch: BranchId,
        character: CharacterId,
        through: Option<u64>,
    ) -> Result<u64, TimelineError> {
        self.validate(character)?;
        self.snapshot.context_epoch_at(branch, character, through)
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
        let character = self.owner.template();
        if branch != self.scope.branch_id
            || guard.selection_generation != self.selection.generation
            || guard.context.is_some_and(|(id, _, _)| id != character)
            || guard
                .accepted_reply_revision
                .is_some_and(|(id, _)| id != character)
            || expected_head != self.snapshot.branch(branch)?.head_sequence
        {
            return Err(TimelineError::ConcurrentWrite);
        }
        if key.starts_with("unity:death:")
            || !command.is_object()
            || drafts.is_empty()
            || drafts.iter().any(|d| !allowed(d, character, false))
        {
            return Err(invalid("invalid private Hardcore actor event"));
        }
        let (snapshot, facts) = self.db.clone().unity_write(|db| {
            // resolve checks Unity's death counter. TimelineStore checks the
            // guard against the private sequence of the latest context reset.
            let b = self.check(db)?;
            let mut store = load(db, branch, &b)?;
            check_links(&store, branch, character, &drafts)?;
            let command = json!({
                "actor_id": b.actor, "owner_id": b.owner.actor().0.to_string(),
                "epoch": b.epoch, "operation": command,
            });
            let facts = store.append_guarded(
                branch,
                expected_head,
                key,
                command.clone(),
                drafts.clone(),
                guard,
            )?;
            let head = store.branch(branch)?.head_sequence;
            persist(
                db,
                &b,
                key,
                Receipt::new(command, drafts, facts.clone()),
                head,
            )?;
            Ok(((store, facts), head != b.head))
        })?;
        self.snapshot = snapshot;
        Ok(facts)
    }
    fn regenerate_admission_branches(
        &self,
        _: SessionId,
        _: CharacterId,
    ) -> Result<Vec<BranchId>, TimelineError> {
        Err(TimelineError::Conflict)
    }
    fn create_session(&mut self, _: SessionId, _: BranchId) -> Result<BranchInfo, TimelineError> {
        Err(TimelineError::Conflict)
    }
    fn bind_owner(&mut self, _: CharacterOwner) -> Result<(), TimelineError> {
        Err(TimelineError::Conflict)
    }
    fn ensure_primary_owner(
        &mut self,
        _: SessionId,
        _: CharacterId,
    ) -> Result<CharacterOwner, TimelineError> {
        Err(TimelineError::Conflict)
    }
    fn append(
        &mut self,
        _: BranchId,
        _: u64,
        _: &str,
        _: Value,
        _: Vec<EventDraft>,
    ) -> Result<Vec<TimelineFact>, TimelineError> {
        Err(TimelineError::Conflict)
    }
    fn fork(&mut self, _: BranchId, _: EventId, _: BranchId) -> Result<BranchInfo, TimelineError> {
        Err(TimelineError::Conflict)
    }
    fn fork_at_player_input(
        &mut self,
        _: BranchId,
        _: EventId,
        _: CharacterId,
        _: BranchId,
    ) -> Result<BranchInfo, TimelineError> {
        Err(TimelineError::Conflict)
    }
    fn fork_at_regenerate_input(
        &mut self,
        _: BranchId,
        _: EventId,
        _: CharacterId,
        _: BranchId,
        _: &RegenerateAdmissionReceipt,
    ) -> Result<BranchInfo, TimelineError> {
        Err(TimelineError::Conflict)
    }
}
