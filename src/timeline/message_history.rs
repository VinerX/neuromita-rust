//! Ranked, immutable chronological publication. The launcher inserts/removes
//! canonical sequence keys; standalone snapshots retain their supplied order.
use std::{fmt, ops::Index, sync::Arc};

use super::domain::ProjectedMessage;
use crate::radix_index::RadixIndex;

#[derive(Clone, Default)]
pub struct MessageHistory(RadixIndex<u64, Arc<ProjectedMessage>>);

impl MessageHistory {
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn get(&self, rank: usize) -> Option<&Arc<ProjectedMessage>> {
        self.0.at_rank(rank).map(|(_, message)| message)
    }
    pub fn last(&self) -> Option<&Arc<ProjectedMessage>> {
        self.len().checked_sub(1).and_then(|i| self.get(i))
    }
    pub fn first(&self) -> Option<&Arc<ProjectedMessage>> {
        self.get(0)
    }
    pub fn iter(
        &self,
    ) -> impl ExactSizeIterator<Item = &Arc<ProjectedMessage>> + DoubleEndedIterator {
        self.iter_from(0)
    }
    pub fn iter_from(
        &self,
        start: usize,
    ) -> impl ExactSizeIterator<Item = &Arc<ProjectedMessage>> + DoubleEndedIterator {
        self.0.iter_from(start).map(|(_, message)| message)
    }

    /// Ordered storage positions, not necessarily event sequence numbers for
    /// independently constructed histories. Shared publications preserve positions.
    pub fn positioned(&self) -> impl ExactSizeIterator<Item = (u64, &Arc<ProjectedMessage>)> {
        self.0.iter().map(|(key, value)| (*key, value))
    }
    pub fn at_position(&self, key: u64) -> Option<&Arc<ProjectedMessage>> {
        self.0.get(&key)
    }
    /// Exact row-structural changes. Shared subtrees are skipped; text and
    /// unrelated payload mutations cannot change the row index.
    pub fn structural_changes(&self, other: &Self, emit: impl FnMut(u64)) {
        self.0.changed(&other.0, Self::same_structure, emit)
    }
    fn same_structure(a: &Arc<ProjectedMessage>, b: &Arc<ProjectedMessage>) -> bool {
        Arc::ptr_eq(a, b)
            || (a.event_id == b.event_id && a.role == b.role && a.request_id == b.request_id)
    }
    /// Remove one visible message by rank, preserving all other storage positions.
    pub fn remove(&mut self, rank: usize) -> Option<Arc<ProjectedMessage>> {
        let key = *self.0.at_rank(rank)?.0;
        self.0.remove(&key)
    }
    /// Structural equality sufficient for the UI's message row/index prefix.
    /// Participants are separately indexed; their changes must also be checked.
    /// Independently ordered histories may conservatively reject reuse.
    pub fn structural_prefix_of(&self, other: &Self) -> bool {
        self.0.is_prefix_of(&other.0, Self::same_structure)
    }

    pub(crate) fn insert_visible(&mut self, message: Arc<ProjectedMessage>) {
        let sequence = message.sequence;
        assert!(
            self.0.insert(sequence, message).is_none(),
            "duplicate canonical message sequence"
        );
    }
    pub(crate) fn remove_visible(&mut self, message: &ProjectedMessage) {
        let removed = self
            .0
            .remove(&message.sequence)
            .expect("visible chronology entry");
        assert_eq!(removed.event_id, message.event_id);
    }

    /// Append in caller order for standalone snapshots and synthetic fixtures.
    /// Unlike canonical launcher insertion, this does not interpret sequence.
    pub fn push(&mut self, message: Arc<ProjectedMessage>) {
        let key = self
            .len()
            .checked_sub(1)
            .and_then(|i| self.0.at_rank(i))
            .map_or(0, |(key, _)| {
                key.checked_add(1).expect("message history key exhausted")
            });
        self.0.insert(key, message);
    }
}
impl FromIterator<Arc<ProjectedMessage>> for MessageHistory {
    fn from_iter<T: IntoIterator<Item = Arc<ProjectedMessage>>>(messages: T) -> Self {
        let mut history = Self::default();
        for (key, message) in (0u64..).zip(messages) {
            history.0.insert(key, message);
        }
        history
    }
}
impl Index<usize> for MessageHistory {
    type Output = Arc<ProjectedMessage>;
    fn index(&self, rank: usize) -> &Self::Output {
        self.get(rank).expect("history rank out of bounds")
    }
}
impl PartialEq for MessageHistory {
    fn eq(&self, other: &Self) -> bool {
        self.0.same_root(&other.0) || (self.len() == other.len() && self.iter().eq(other.iter()))
    }
}
impl Eq for MessageHistory {}
impl fmt::Debug for MessageHistory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}
