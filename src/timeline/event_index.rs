//! Immutable publications over an EventId-keyed, path-compressed binary radix tree.
//! Each mutation copy-on-writes only its search path; canonical prefixes make
//! differences between independently retained versions exact, without hashing.
use std::{fmt, ops::Index, sync::Arc};

use super::EventId;

use crate::radix_index::{RadixIndex, RadixKey};
impl RadixKey for EventId {
    fn bits(self) -> u128 {
        self.0.as_u128()
    }
}

/// Shared immutable event membership. Clone is constant time, membership and
/// mutation traverse at most 128 compressed branches, independent of history.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct EventSet(RadixIndex<EventId, ()>);
impl EventSet {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn contains(&self, id: &EventId) -> bool {
        self.0.get(id).is_some()
    }
    pub fn iter(&self) -> impl ExactSizeIterator<Item = &EventId> {
        self.0.iter().map(|(id, _)| id)
    }
    pub fn insert(&mut self, id: EventId) -> bool {
        if self.contains(&id) {
            false
        } else {
            self.0.insert(id, ());
            true
        }
    }
    pub fn remove(&mut self, id: &EventId) -> bool {
        self.0.remove(id).is_some()
    }
    pub fn clear(&mut self) {
        self.0 = RadixIndex::default();
    }
    pub(crate) fn changed(&self, other: &Self, mut emit: impl FnMut(EventId)) {
        self.0.changed(&other.0, |_, _| true, &mut emit)
    }
}
impl FromIterator<EventId> for EventSet {
    fn from_iter<T: IntoIterator<Item = EventId>>(iter: T) -> Self {
        let mut result = Self::new();
        for id in iter {
            result.insert(id);
        }
        result
    }
}
impl fmt::Debug for EventSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.iter()).finish()
    }
}

/// Immutable event-keyed payload index. Both the radix nodes and individual
/// payloads are shared by published versions, including inherited participants.
pub struct SharedEventMap<V>(RadixIndex<EventId, Arc<V>>);
impl<V> Clone for SharedEventMap<V> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl<V> Default for SharedEventMap<V> {
    fn default() -> Self {
        Self(RadixIndex::default())
    }
}
impl<V> SharedEventMap<V> {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn get(&self, id: &EventId) -> Option<&V> {
        self.get_shared(id).map(Arc::as_ref)
    }
    pub fn contains_key(&self, id: &EventId) -> bool {
        self.get(id).is_some()
    }
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&EventId, &V)> {
        self.0.iter().map(|(id, v)| (id, v.as_ref()))
    }
    pub fn insert(&mut self, id: EventId, value: V) {
        self.insert_shared(id, Arc::new(value));
    }
    pub fn remove(&mut self, id: &EventId) {
        self.0.remove(id);
    }
    pub(crate) fn get_shared(&self, id: &EventId) -> Option<&Arc<V>> {
        self.0.get(id)
    }
    pub(crate) fn insert_shared(&mut self, id: EventId, value: Arc<V>) {
        if self
            .get_shared(&id)
            .is_some_and(|old| Arc::ptr_eq(old, &value))
        {
            return;
        }
        self.0.insert(id, value);
    }
}
impl<V: PartialEq> SharedEventMap<V> {
    /// Visits precisely the keys whose membership or value differs.
    pub fn changed(&self, other: &Self, emit: impl FnMut(EventId)) {
        self.0
            .changed(&other.0, |a, b| Arc::ptr_eq(a, b) || a == b, emit)
    }
}
impl<V> FromIterator<(EventId, V)> for SharedEventMap<V> {
    fn from_iter<T: IntoIterator<Item = (EventId, V)>>(iter: T) -> Self {
        let mut map = Self::new();
        for (id, value) in iter {
            map.insert(id, value);
        }
        map
    }
}
impl<V: PartialEq> PartialEq for SharedEventMap<V> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}
impl<V: Eq> Eq for SharedEventMap<V> {}
impl<V: fmt::Debug> fmt::Debug for SharedEventMap<V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.iter()).finish()
    }
}
impl<V> Index<&EventId> for SharedEventMap<V> {
    type Output = V;
    fn index(&self, id: &EventId) -> &V {
        self.get(id).expect("missing event")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

    fn id(n: u128) -> EventId {
        EventId(uuid::Uuid::from_u128(n))
    }
    fn next(state: &mut u128) -> u128 {
        *state ^= *state << 17;
        *state ^= *state >> 29;
        *state ^= *state << 43;
        *state
    }

    #[test]
    fn persistent_index_matches_ordered_oracles_across_retained_versions() {
        let mut map = SharedEventMap::new();
        let mut set = EventSet::new();
        let mut expected = BTreeMap::new();
        let mut versions = Vec::new();
        let mut seed = 0x5a12bde19u128;
        let mut keys: Vec<_> = (0..400).map(|_| id(next(&mut seed))).collect();
        keys.extend([
            id(0),
            id(1),
            id(2),
            id(u128::MAX),
            id(1 << 127),
            id((1 << 127) + 1),
        ]);
        for step in 0..4000 {
            let k = keys[(next(&mut seed) % keys.len() as u128) as usize];
            if step % 5 == 0 {
                map.remove(&k);
                assert_eq!(set.remove(&k), expected.remove(&k).is_some());
            } else {
                map.insert(k, step);
                assert_eq!(set.insert(k), expected.insert(k, step).is_none());
            }
            assert_eq!(map.len(), expected.len());
            assert_eq!(set.len(), expected.len());
            assert_eq!(map.get(&k), expected.get(&k));
            if step % 31 == 0 {
                assert_eq!(
                    map.iter().collect::<Vec<_>>(),
                    expected.iter().collect::<Vec<_>>()
                );
                assert_eq!(
                    set.iter().collect::<Vec<_>>(),
                    expected.keys().collect::<Vec<_>>()
                );
                versions.push((map.clone(), set.clone(), expected.clone()));
            }
        }
        for (old_map, old_set, old_expected) in versions {
            assert_eq!(
                old_map.iter().collect::<Vec<_>>(),
                old_expected.iter().collect::<Vec<_>>()
            );
            let mut observed = BTreeSet::new();
            old_set.changed(&set, |event| {
                assert!(observed.insert(event));
            });
            let a: BTreeSet<_> = old_expected.keys().copied().collect();
            let b: BTreeSet<_> = expected.keys().copied().collect();
            assert_eq!(observed, a.symmetric_difference(&b).copied().collect());
        }
    }

    #[test]
    fn differences_align_nested_and_disjoint_prefixes_even_without_sharing() {
        let pool: Vec<_> = [0, 1, 2, 3, 7, 8, 15, 16, 1 << 64, 1 << 127, u128::MAX]
            .into_iter()
            .map(id)
            .collect();
        let mut seed = 31u128;
        for _ in 0..2000 {
            let a_mask = next(&mut seed);
            let b_mask = next(&mut seed);
            let a: BTreeSet<_> = pool
                .iter()
                .enumerate()
                .filter(|(i, _)| a_mask & (1 << i) != 0)
                .map(|(_, id)| *id)
                .collect();
            let b: BTreeSet<_> = pool
                .iter()
                .enumerate()
                .filter(|(i, _)| b_mask & (1 << i) != 0)
                .map(|(_, id)| *id)
                .collect();
            let x: EventSet = a.iter().copied().collect();
            let y: EventSet = b.iter().rev().copied().collect();
            let mut changed = BTreeSet::new();
            x.changed(&y, |id| {
                assert!(changed.insert(id));
            });
            assert_eq!(changed, a.symmetric_difference(&b).copied().collect());
            assert_eq!(x == y, a == b);
        }
    }

    #[test]
    fn map_difference_includes_value_edits_but_not_equal_rebuilt_payloads() {
        let mut seed = 1234567u128;
        let keys: Vec<_> = (0..257).map(|_| id(next(&mut seed))).collect();
        let mut a = SharedEventMap::new();
        let mut oracle = BTreeMap::new();
        for (i, key) in keys.iter().enumerate() {
            a.insert(*key, i);
            oracle.insert(*key, i);
        }
        let mut b = a.clone();
        let mut newer = oracle.clone();
        for i in 0..1000 {
            let key = keys[(next(&mut seed) % keys.len() as u128) as usize];
            if i % 7 == 0 {
                b.remove(&key);
                newer.remove(&key);
            } else {
                b.insert(key, i);
                newer.insert(key, i);
            }
            if i % 13 == 0 {
                let expected: BTreeSet<_> = oracle
                    .keys()
                    .chain(newer.keys())
                    .copied()
                    .filter(|key| oracle.get(key) != newer.get(key))
                    .collect();
                let mut changed = BTreeSet::new();
                a.changed(&b, |key| {
                    assert!(changed.insert(key));
                });
                assert_eq!(changed, expected);
                let rebuilt: SharedEventMap<_> =
                    newer.iter().rev().map(|(k, v)| (*k, *v)).collect();
                let mut count = 0;
                b.changed(&rebuilt, |_| count += 1);
                assert_eq!(count, 0);
                if i % 39 == 0 {
                    a = b.clone();
                    oracle = newer.clone();
                }
            }
        }
    }

    #[test]
    fn one_edit_shares_every_off_path_subtree_and_untouched_payload() {
        let mut map = SharedEventMap::new();
        let mut seed = 0xdeadbeefu128;
        let keys: Vec<_> = (0..10000)
            .map(|i| {
                let k = id(next(&mut seed));
                map.insert(k, vec![i]);
                k
            })
            .collect();
        let old = map.clone();
        let target = keys[5000];
        let untouched = keys[9999];
        map.insert(target, vec![99999]);
        assert_eq!(old.get(&target), Some(&vec![5000]));
        assert_eq!(map.get(&target), Some(&vec![99999]));
        assert!(Arc::ptr_eq(
            old.get_shared(&untouched).unwrap(),
            map.get_shared(&untouched).unwrap()
        ));
        let copied = old.0.count_replaced_nodes(&map.0);
        assert!(
            copied <= 129,
            "{copied} copied nodes exceeds maximum path length"
        );
        println!("10k replacement copied {copied} radix nodes");
    }
}
