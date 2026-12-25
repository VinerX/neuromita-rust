use std::collections::BTreeMap;

use super::{
    SessionTimeline,
    character_projection::extend_memories,
    domain::{EventKind, TimelineError, TimelineFact},
    prefix::CommittedPrefix,
};
use crate::{identity::CharacterId, memory::CharacterMemories};

/// Private to one maintenance worker. No character receives another actor's projection.
#[derive(Default)]
pub(crate) struct MemoryExpiry {
    prefix: Option<CommittedPrefix>,
    books: BTreeMap<CharacterId, CharacterMemories>,
    #[cfg(test)]
    pub(super) replayed: usize,
}

impl MemoryExpiry {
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
        let read = timeline.read_projection_prefix(at, self.prefix)?;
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
        self.prefix = Some(read.prefix);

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
