use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use super::{
    ContextAnchor, SessionTimeline,
    character_projection::extend_memories,
    domain::{ActorKey, EventKind, TimelineError, TimelineFact},
    prefix::CommittedPrefix,
    selection::TimelineTurn,
};
use crate::{
    identity::CharacterId,
    memory::{CharacterMemories, MemoryRecord},
};

/// One per character registry. Callers hold the owning timeline before entering
/// either operation. The projection lock never spans a retrieval cache update.
#[derive(Clone, Default)]
pub(crate) struct SharedMemoryProjection(Arc<Mutex<MemoryProjection>>);

impl SharedMemoryProjection {
    pub(crate) fn expire(
        &self,
        timeline: &mut SessionTimeline,
        now: u64,
    ) -> Result<usize, TimelineError> {
        self.0
            .lock()
            .map_err(|_| TimelineError::Invalid("memory projection poisoned"))?
            .run(timeline, now)
    }

    pub(crate) fn snapshot(
        &self,
        timeline: &SessionTimeline,
        turn: TimelineTurn,
    ) -> Result<Vec<MemoryRecord>, TimelineError> {
        self.0
            .lock()
            .map_err(|_| TimelineError::Invalid("memory projection poisoned"))?
            .snapshot(timeline, turn)
    }
}

#[derive(Default)]
pub(super) struct MemoryProjection {
    prefix: Option<CommittedPrefix>,
    private_owner: Option<ActorKey>,
    books: BTreeMap<CharacterId, CharacterMemories>,
    #[cfg(test)]
    pub(super) replayed: usize,
}

impl MemoryProjection {
    pub(super) fn snapshot(
        &mut self,
        timeline: &SessionTimeline,
        turn: TimelineTurn,
    ) -> Result<Vec<MemoryRecord>, TimelineError> {
        timeline.assert_selection(turn.selection)?;
        let at = timeline.anchor();
        if at.through != turn.context_head {
            return Err(TimelineError::ConcurrentWrite);
        }
        self.update(timeline, at)?;
        let current = if turn.trigger.is_none() {
            timeline.current_primary_turn(turn.character)?
        } else {
            timeline.capture_turn(turn.character, turn.trigger, timeline.anchor())?
        };
        if current != turn {
            return Err(TimelineError::ConcurrentWrite);
        }
        Ok(self
            .books
            .get(&turn.character)
            .map(CharacterMemories::all)
            .unwrap_or_default())
    }

    fn update(
        &mut self,
        timeline: &SessionTimeline,
        at: ContextAnchor,
    ) -> Result<(), TimelineError> {
        // Private journals share the branch and may reuse external event IDs.
        let owner = timeline
            .store
            .instance_binding()
            .map(|(owner, _, _)| owner.key());
        let previous = self.prefix.filter(|_| self.private_owner == owner);
        let read = timeline.read_projection_prefix(at, previous)?;
        if !read.extends {
            self.books.clear();
        }
        // A failed replay must never leave partially applied changes certified.
        self.prefix = None;
        for fact in &read.facts {
            self.observe(fact)?;
        }
        #[cfg(test)]
        {
            self.replayed = read.facts.len();
        }
        self.private_owner = owner;
        self.prefix = Some(read.prefix);

        Ok(())
    }

    pub(crate) fn run(
        &mut self,
        timeline: &mut SessionTimeline,
        now: u64,
    ) -> Result<usize, TimelineError> {
        if !timeline.prepare_memory_maintenance()? {
            *self = Self::default();
            return Ok(0);
        }
        let selected = timeline.selection();
        timeline.assert_selection(selected)?;
        let at = timeline.anchor();
        self.update(timeline, at)?;

        // Only our own committed drafts may advance the expected head. A concurrent
        // writer invalidates the append and its facts are replayed on the next pass.
        let mut head = at.through;
        let mut total = 0;
        for character in CharacterId::ALL {
            if let Some(book) = self.books.get(&character) {
                let count = timeline.commit_expirations(selected, head, character, now, book)?;
                head += count as u64;
                total += count;
            }
        }
        Ok(total)
    }

    fn observe(&mut self, fact: &TimelineFact) -> Result<(), TimelineError> {
        match fact.draft.kind {
            EventKind::CharacterContextReset => {
                for &character in &fact.draft.observers {
                    if let Some(book) = self.books.get_mut(&character) {
                        extend_memories(book, std::slice::from_ref(fact), character)?;
                    }
                }
            }
            EventKind::CharacterMemoryChanged | EventKind::CharacterMessage => {
                if let Some(character) = fact.draft.actor.as_deref().and_then(CharacterId::parse) {
                    extend_memories(
                        self.books.entry(character).or_default(),
                        std::slice::from_ref(fact),
                        character,
                    )?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}
