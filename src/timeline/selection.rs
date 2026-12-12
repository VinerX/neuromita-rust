use serde_json::json;

use crate::identity::{CharacterId, EventId};

#[cfg(test)]
use super::domain::SessionId;
use super::{
    ContextAnchor, ContextReadVersion,
    conversation::{ActorConversationMessage, append_actor_conversation_message},
    domain::{
        ActorContextFence, ActorKey, AppendContextGuard, AppendGuard, BranchId, EventDraft,
        EventKind, TimelineError, TimelineFact, TimelineRepository,
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimelineSelection {
    pub branch_id: BranchId,
    pub generation: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimelineAdmission {
    pub selection: TimelineSelection,
    pub context_epoch: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimelineTurn {
    pub selection: TimelineSelection,
    pub context_head: u64,
    pub character: CharacterId,
    /// Instance that captured this turn. The template alone cannot fence two
    /// live instances of the same character apart.
    pub owner: ActorKey,
    pub context_epoch: u64,
    pub trigger: Option<EventId>,
}

#[cfg(test)]
impl TimelineTurn {
    /// Fixture turn that belongs to no live session. Production turns always
    /// come from a workspace capture and carry a bound instance key.
    pub(crate) fn fixture(
        selection: TimelineSelection,
        character: CharacterId,
        context_head: u64,
        context_epoch: u64,
        trigger: Option<EventId>,
    ) -> Self {
        Self {
            selection,
            context_head,
            character,
            owner: ActorKey::new(SessionId::new(), crate::identity::ActorId::new()),
            context_epoch,
            trigger,
        }
    }
}

/// The checked provenance of an exact context read. A legacy TimelineTurn
/// does not carry this capability and cannot be substituted for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActorContextAdmission {
    selection: TimelineSelection,
    fence: ActorContextFence,
}

impl ActorContextAdmission {
    pub fn owner(self) -> ActorKey {
        self.fence.owner
    }

    pub fn through(self) -> u64 {
        self.fence.through
    }

    pub fn epoch(self) -> u64 {
        self.fence.epoch
    }

    pub(crate) fn append_guard(self) -> AppendGuard {
        AppendGuard {
            selection_generation: self.selection.generation,
            context: Some(AppendContextGuard::Actor(self.fence)),
            accepted_reply_revision: None,
        }
    }
}

/// Exact dialogue prefix only. Missing template memories or state are not
/// resolved through the primary instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActorContextSnapshot {
    admission: ActorContextAdmission,
    messages: Vec<TimelineFact>,
    read_version: ContextReadVersion,
}

impl ActorContextSnapshot {
    pub fn admission(&self) -> ActorContextAdmission {
        self.admission
    }

    pub fn messages(&self) -> &[TimelineFact] {
        &self.messages
    }

    pub fn read_version(&self) -> ContextReadVersion {
        self.read_version
    }
}

/// Durable compare-and-set selection independent of the chosen storage engine.
/// Selecting even the same branch must advance the generation.
pub trait TimelineSelectionRepository {
    fn selection(&self) -> Result<Option<TimelineSelection>, TimelineError>;
    fn select_branch(
        &mut self,
        branch: BranchId,
        expected: Option<TimelineSelection>,
    ) -> Result<TimelineSelection, TimelineError>;
}

#[derive(Default)]
pub struct SessionWorkspace {
    selected: Option<TimelineSelection>,
}

impl SessionWorkspace {
    pub fn from_selection(selection: TimelineSelection) -> Self {
        Self {
            selected: Some(selection),
        }
    }

    pub fn install_selection(&mut self, selection: TimelineSelection) {
        self.selected = Some(selection);
    }

    pub fn selected(&self) -> Option<TimelineSelection> {
        self.selected
    }

    pub fn select(
        &mut self,
        store: &dyn TimelineRepository,
        branch: BranchId,
        expected: Option<TimelineSelection>,
    ) -> Result<TimelineSelection, TimelineError> {
        store.branch(branch)?;
        if self.selected != expected {
            return Err(TimelineError::ConcurrentWrite);
        }
        let generation = self.selected.map_or(1, |selection| {
            selection.generation.checked_add(1).unwrap_or(0)
        });
        if generation == 0 {
            return Err(TimelineError::Invalid("selection generation overflow"));
        }
        let selection = TimelineSelection {
            branch_id: branch,
            generation,
        };
        self.selected = Some(selection);
        Ok(selection)
    }

    pub fn capture(
        &self,
        store: &dyn TimelineRepository,
        character: CharacterId,
        trigger: Option<EventId>,
    ) -> Result<TimelineTurn, TimelineError> {
        let selection = self.selected.ok_or(TimelineError::NotFound)?;
        let context_head = store.branch(selection.branch_id)?.head_sequence;
        self.capture_at(store, character, trigger, context_head)
    }

    /// The knowledge epoch must describe the prompt snapshot, not a later
    /// repository head observed while preparing the request.
    pub fn capture_at(
        &self,
        store: &dyn TimelineRepository,
        character: CharacterId,
        trigger: Option<EventId>,
        context_head: u64,
    ) -> Result<TimelineTurn, TimelineError> {
        let selection = self.selected.ok_or(TimelineError::NotFound)?;
        let current_head = store.branch(selection.branch_id)?.head_sequence;
        if context_head > current_head {
            return Err(TimelineError::Invalid(
                "context position exceeds branch head",
            ));
        }
        if let Some(trigger) = trigger
            && !store.knows(selection.branch_id, character, trigger, Some(current_head))?
        {
            return Err(TimelineError::Invalid("character does not know trigger"));
        }
        Ok(TimelineTurn {
            selection,
            context_head,
            character,
            owner: Self::primary_actor(store, selection.branch_id, character)?,
            context_epoch: store.context_epoch_at(
                selection.branch_id,
                character,
                Some(context_head),
            )?,
            trigger,
        })
    }

    /// A turn belongs to the primary instance of its template. Sessions created
    /// without one are rejected at open, so this never invents a key.
    fn primary_actor(
        store: &dyn TimelineRepository,
        branch: BranchId,
        character: CharacterId,
    ) -> Result<ActorKey, TimelineError> {
        let session = store.branch(branch)?.session_id;
        store
            .owners(session)?
            .into_iter()
            .find(|owner| owner.is_primary() && owner.template() == character)
            .map(|owner| owner.key())
            .ok_or_else(|| {
                TimelineError::Storage("session has no primary actor for the turn".into())
            })
    }

    /// Capture the exact observed messages at a stable branch cutoff. An
    /// instance reset advances its own knowledge epoch and folds away only that
    /// instance's earlier direct observations.
    pub fn capture_actor_context(
        &self,
        store: &dyn TimelineRepository,
        owner: ActorKey,
        through: Option<u64>,
        trigger: Option<EventId>,
    ) -> Result<ActorContextSnapshot, TimelineError> {
        let selection = self.selected.ok_or(TimelineError::NotFound)?;
        let branch = selection.branch_id;
        let branch_head = store.branch(branch)?.head_sequence;
        let through = through.unwrap_or(branch_head);
        if through > branch_head {
            return Err(TimelineError::Invalid("read position exceeds branch head"));
        }
        let mut messages = Vec::new();
        let mut epoch = 0;
        for fact in store.read_actor_events(branch, owner, 0, Some(through), i64::MAX as usize)? {
            if fact.draft.kind == EventKind::CharacterContextReset {
                messages.clear();
                epoch = fact.sequence;
            } else if fact.draft.kind.is_message() {
                messages.push(fact);
            }
        }
        if let Some(trigger) = trigger
            && !messages.iter().any(|fact| fact.draft.id == trigger)
        {
            return Err(TimelineError::NotFound);
        }
        Ok(ActorContextSnapshot {
            admission: ActorContextAdmission {
                selection,
                fence: ActorContextFence {
                    branch,
                    owner,
                    through,
                    epoch,
                    trigger,
                },
            },
            messages,
            read_version: ContextReadVersion::for_actor(
                ContextAnchor {
                    branch_id: branch.0,
                    through,
                },
                owner,
                branch_head,
                epoch,
                selection,
            ),
        })
    }

    /// The repository repeats the exact context check atomically at commit.
    /// This first slice publishes only one text message, not generated effects.
    pub fn accept_actor_message(
        &self,
        store: &mut dyn TimelineRepository,
        admission: ActorContextAdmission,
        message: ActorConversationMessage,
    ) -> Result<TimelineFact, TimelineError> {
        if self.selected != Some(admission.selection) {
            return Err(TimelineError::ConcurrentWrite);
        }
        let branch = admission.selection.branch_id;
        let head = store.branch(branch)?.head_sequence;
        append_actor_conversation_message(store, branch, head, admission.append_guard(), message)
    }

    /// Record the reset rather than deleting facts or importing template state.
    /// This helper is not connected to the public wire commands.
    pub fn reset_actor_context(
        &self,
        store: &mut dyn TimelineRepository,
        expected: TimelineSelection,
        owner: ActorKey,
        operation: EventId,
    ) -> Result<TimelineFact, TimelineError> {
        if self.selected != Some(expected) {
            return Err(TimelineError::ConcurrentWrite);
        }
        let branch = expected.branch_id;
        let info = store.branch(branch)?;
        if info.session_id != owner.session {
            return Err(TimelineError::NotFound);
        }
        let mut draft = EventDraft::actor_context_reset(owner.actor);
        draft.id = operation;
        let result = store.append_guarded(
            branch,
            info.head_sequence,
            &format!("actor-context-reset:{}", operation.0),
            json!({}),
            vec![draft],
            AppendGuard {
                selection_generation: expected.generation,
                context: None,
                accepted_reply_revision: None,
            },
        )?;
        result
            .into_iter()
            .next()
            .ok_or(TimelineError::Invalid("actor reset must commit one fact"))
    }

    pub fn assert_current(
        &self,
        store: &dyn TimelineRepository,
        turn: TimelineTurn,
    ) -> Result<(), TimelineError> {
        if self.selected != Some(turn.selection)
            || Self::context_epoch(store, turn.selection.branch_id, turn.character)?
                != turn.context_epoch
        {
            return Err(TimelineError::ConcurrentWrite);
        }
        if let Some(trigger) = turn.trigger
            && !store.knows(turn.selection.branch_id, turn.character, trigger, None)?
        {
            return Err(TimelineError::ConcurrentWrite);
        }
        Ok(())
    }

    fn context_epoch(
        store: &dyn TimelineRepository,
        branch: BranchId,
        character: CharacterId,
    ) -> Result<u64, TimelineError> {
        store.context_epoch(branch, character)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::timeline::domain::{EventDraft, EventKind, SessionId, TimelineStore};

    #[test]
    fn selecting_same_branch_still_invalidates_old_pins() {
        let mut store = TimelineStore::new();
        let branch = BranchId::new();
        store.create_session(SessionId::new(), branch).unwrap();
        let mut workspace = SessionWorkspace::default();
        let selected = workspace.select(&store, branch, None).unwrap();
        let pinned = workspace.capture(&store, CharacterId::Crazy, None).unwrap();
        let again = workspace.select(&store, branch, Some(selected)).unwrap();
        assert_ne!(again, selected);
        assert_eq!(
            workspace.assert_current(&store, pinned),
            Err(TimelineError::ConcurrentWrite)
        );
    }

    #[test]
    fn reset_rejects_existing_pins_without_erasing_event_history() {
        let mut store = TimelineStore::new();
        let branch = BranchId::new();
        store.create_session(SessionId::new(), branch).unwrap();
        let mut workspace = SessionWorkspace::default();
        workspace.select(&store, branch, None).unwrap();
        let pinned = workspace.capture(&store, CharacterId::Crazy, None).unwrap();
        let mut reset = EventDraft::new(EventKind::CharacterContextReset);
        reset.observers.insert(CharacterId::Crazy);
        store
            .append(branch, 0, "reset", json!({}), vec![reset])
            .unwrap();
        assert_eq!(
            workspace.assert_current(&store, pinned),
            Err(TimelineError::ConcurrentWrite)
        );
        assert_eq!(store.branch(branch).unwrap().head_sequence, 1);
    }

    #[test]
    fn late_facts_do_not_invalidate_pin_without_context_reset() {
        let mut store = TimelineStore::new();
        let branch = BranchId::new();
        store.create_session(SessionId::new(), branch).unwrap();
        let mut workspace = SessionWorkspace::default();
        workspace.select(&store, branch, None).unwrap();
        let pinned = workspace.capture(&store, CharacterId::Crazy, None).unwrap();
        store
            .append(
                branch,
                0,
                "world",
                json!({}),
                vec![EventDraft::new(EventKind::UnityEvent)],
            )
            .unwrap();
        assert_eq!(workspace.assert_current(&store, pinned), Ok(()));
    }
}
