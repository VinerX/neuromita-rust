//! Shared immutable ordered radix index. Key bits define canonical subtree intervals.
use std::sync::Arc;

/// Key bits must uniquely identify keys; their numerical order defines rank.
pub trait RadixKey: Copy + Eq {
    fn bits(self) -> u128;
}
impl RadixKey for u64 {
    fn bits(self) -> u128 {
        self.into()
    }
}

/// An associative aggregate over ordered leaves, with Default as the empty
/// aggregate. `()` adds no stored aggregate for ordinary-rank indexes.
pub trait Measure<V>: Clone + Default {
    fn leaf(value: &V) -> Self;
    fn combine(left: Self, right: Self) -> Self;
}
impl<V> Measure<V> for () {
    fn leaf(_: &V) -> Self {}
    fn combine(_: Self, _: Self) -> Self {}
}

type Link<K, V, M> = Arc<Node<K, V, M>>;

#[derive(Clone)]
enum Node<K, V, M> {
    Leaf(K, V),
    Branch {
        prefix: u128,
        bit: u32,
        len: usize,
        measure: M,
        left: Link<K, V, M>,
        right: Link<K, V, M>,
    },
}

fn key<K: RadixKey>(id: K) -> u128 {
    id.bits()
}
fn common(a: u128, b: u128) -> u32 {
    (a ^ b).leading_zeros()
}
fn right(key: u128, bit: u32) -> bool {
    key & (1u128 << (127 - bit)) != 0
}

impl<K: RadixKey, V, M: Measure<V>> Node<K, V, M> {
    fn prefix(&self) -> u128 {
        match self {
            Self::Leaf(id, _) => key(*id),
            Self::Branch { prefix, .. } => *prefix,
        }
    }
    fn bit(&self) -> u32 {
        match self {
            Self::Leaf(..) => 128,
            Self::Branch { bit, .. } => *bit,
        }
    }
    fn len(&self) -> usize {
        match self {
            Self::Leaf(..) => 1,
            Self::Branch { len, .. } => *len,
        }
    }
    fn measure(&self) -> M {
        match self {
            Self::Leaf(_, value) => M::leaf(value),
            Self::Branch { measure, .. } => measure.clone(),
        }
    }
    fn branch(bit: u32, left: Link<K, V, M>, right: Link<K, V, M>) -> Self {
        let prefix = if bit == 0 {
            0
        } else {
            left.prefix() & (u128::MAX << (128 - bit))
        };
        Self::Branch {
            prefix,
            bit,
            len: left.len() + right.len(),
            measure: M::combine(left.measure(), right.measure()),
            left,
            right,
        }
    }
    fn get(&self, id: &K) -> Option<&V> {
        match self {
            Self::Leaf(found, v) => (found == id).then_some(v),
            Self::Branch {
                bit,
                prefix,
                left,
                right: r,
                ..
            } => {
                let k = key(*id);
                if common(*prefix, k) < *bit {
                    return None;
                }
                if right(k, *bit) {
                    r.get(id)
                } else {
                    left.get(id)
                }
            }
        }
    }
}

impl<K: RadixKey + std::fmt::Debug, V: Clone, M: Measure<V>> Node<K, V, M> {
    fn insert(node: &mut Link<K, V, M>, id: K, value: V) -> Option<V> {
        let k = key(id);
        let split = common(node.prefix(), k);
        if split < node.bit() {
            let new = Arc::new(Self::Leaf(id, value));
            let prior = Arc::clone(node);
            let (left, r) = if right(k, split) {
                (prior, new)
            } else {
                (new, prior)
            };
            *node = Arc::new(Self::branch(split, left, r));
            return None;
        }
        match Arc::make_mut(node) {
            Self::Leaf(found, v) => {
                debug_assert_eq!(*found, id);
                Some(std::mem::replace(v, value))
            }
            Self::Branch {
                bit,
                len,
                measure,
                left,
                right: r,
                ..
            } => {
                let child = if right(k, *bit) { &mut *r } else { &mut *left };
                let old = Self::insert(child, id, value);
                if old.is_none() {
                    *len += 1;
                }
                *measure = M::combine(left.measure(), r.measure());
                old
            }
        }
    }
    fn remove_present(node: &mut Link<K, V, M>, id: &K) -> V {
        let (child, sibling) = match node.as_ref() {
            Self::Branch {
                bit,
                left,
                right: r,
                ..
            } => {
                if right(key(*id), *bit) {
                    (r, left)
                } else {
                    (left, r)
                }
            }
            Self::Leaf(..) => unreachable!("root leaf handled by index"),
        };
        if let Self::Leaf(found, value) = child.as_ref() {
            debug_assert_eq!(found, id);
            let value = value.clone();
            *node = Arc::clone(sibling);
            return value;
        }
        match Arc::make_mut(node) {
            Self::Branch {
                bit,
                len,
                measure,
                left,
                right: r,
                ..
            } => {
                let value = Self::remove_present(if right(key(*id), *bit) { r } else { left }, id);
                *len -= 1;
                *measure = M::combine(left.measure(), r.measure());
                value
            }
            Self::Leaf(..) => unreachable!(),
        }
    }
}

pub struct MeasuredRadixIndex<K, V, M>(Option<Link<K, V, M>>);
pub type RadixIndex<K, V> = MeasuredRadixIndex<K, V, ()>;
impl<K: RadixKey, V, M: Measure<V>> Default for MeasuredRadixIndex<K, V, M> {
    fn default() -> Self {
        Self(None)
    }
}
impl<K: RadixKey, V, M: Measure<V>> Clone for MeasuredRadixIndex<K, V, M> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl<K: RadixKey, V, M: Measure<V>> MeasuredRadixIndex<K, V, M> {
    pub fn len(&self) -> usize {
        self.0.as_ref().map_or(0, |node| node.len())
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_none()
    }
    pub fn get(&self, id: &K) -> Option<&V> {
        self.0.as_ref()?.get(id)
    }
    pub fn iter(&self) -> Iter<'_, K, V, M> {
        Iter::new(self.0.as_deref(), 0)
    }
    pub fn same_root(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}
impl<K: RadixKey, V, M: Measure<V>> MeasuredRadixIndex<K, V, M> {
    pub fn measure(&self) -> M {
        self.0
            .as_ref()
            .map_or_else(M::default, |node| node.measure())
    }

    /// Select a leaf by an additive nonnegative weight of the aggregate.
    /// Returns its key, value, ordinary rank, and offset within the leaf weight.
    pub fn at_weighted_rank(
        &self,
        mut rank: usize,
        weight: impl Fn(&M) -> usize,
    ) -> Option<(&K, &V, usize, usize)> {
        let mut node = self.0.as_deref()?;
        if rank >= weight(&node.measure()) {
            return None;
        }
        let mut leaf_rank = 0;
        loop {
            match node {
                Node::Leaf(k, v) => return Some((k, v, leaf_rank, rank)),
                Node::Branch { left, right, .. } => {
                    let n = weight(&left.measure());
                    if rank < n {
                        node = left;
                    } else {
                        rank -= n;
                        leaf_rank += left.len();
                        node = right;
                    }
                }
            }
        }
    }
    pub fn at_rank(&self, mut rank: usize) -> Option<(&K, &V)> {
        let mut node = self.0.as_deref()?;
        if rank >= node.len() {
            return None;
        }
        loop {
            match node {
                Node::Leaf(k, v) => return Some((k, v)),
                Node::Branch { left, right, .. } => {
                    if rank < left.len() {
                        node = left;
                    } else {
                        rank -= left.len();
                        node = right;
                    }
                }
            }
        }
    }
    pub fn rank(&self, key: K) -> Option<usize> {
        let mut node = self.0.as_deref()?;
        let mut rank = 0;
        loop {
            match node {
                Node::Leaf(k, _) => return (*k == key).then_some(rank),
                Node::Branch {
                    prefix,
                    bit,
                    left,
                    right: r,
                    ..
                } => {
                    if common(*prefix, key.bits()) < *bit {
                        return None;
                    }
                    if right(key.bits(), *bit) {
                        rank += left.len();
                        node = r;
                    } else {
                        node = left;
                    }
                }
            }
        }
    }
    pub fn iter_from(&self, start: usize) -> Iter<'_, K, V, M> {
        Iter::new(self.0.as_deref(), start)
    }

    // Containment of all old keys plus exact rank of the old final key proves
    // there are no inserted keys in the old prefix. Shared subtrees need no scan.
    pub fn is_prefix_of(&self, other: &Self, equal: impl Fn(&V, &V) -> bool) -> bool {
        let Some(old) = &self.0 else {
            return true;
        };
        let Some(new) = &other.0 else {
            return false;
        };
        let Some((last, _)) = self.at_rank(self.len() - 1) else {
            unreachable!()
        };
        if other.rank(*last) != Some(self.len() - 1) {
            return false;
        }
        fn contained<K: RadixKey, V, M: Measure<V>>(
            a: &Link<K, V, M>,
            b: &Link<K, V, M>,
            equal: &impl Fn(&V, &V) -> bool,
        ) -> bool {
            if Arc::ptr_eq(a, b) {
                return true;
            }
            let da = a.bit();
            let db = b.bit();
            if common(a.prefix(), b.prefix()) < da.min(db) || da < db {
                return false;
            }
            if da == db {
                match (a.as_ref(), b.as_ref()) {
                    (Node::Leaf(_, a), Node::Leaf(_, b)) => equal(a, b),
                    (
                        Node::Branch {
                            left: al,
                            right: ar,
                            ..
                        },
                        Node::Branch {
                            left: bl,
                            right: br,
                            ..
                        },
                    ) => contained(al, bl, equal) && contained(ar, br, equal),
                    _ => unreachable!("matching depth"),
                }
            } else {
                let Node::Branch { left, right: r, .. } = b.as_ref() else {
                    unreachable!()
                };
                contained(a, if right(a.prefix(), db) { r } else { left }, equal)
            }
        }
        contained(old, new, &equal)
    }

    pub fn changed(&self, other: &Self, equal: impl Fn(&V, &V) -> bool, mut emit: impl FnMut(K)) {
        difference(self.0.as_ref(), other.0.as_ref(), &equal, &mut emit)
    }
    #[cfg(test)]
    pub fn count_replaced_nodes(&self, other: &Self) -> usize {
        fn count<K: RadixKey, V, M: Measure<V>>(a: &Link<K, V, M>, b: &Link<K, V, M>) -> usize {
            if Arc::ptr_eq(a, b) {
                return 0;
            }
            match (a.as_ref(), b.as_ref()) {
                (
                    Node::Branch {
                        left: al,
                        right: ar,
                        ..
                    },
                    Node::Branch {
                        left: bl,
                        right: br,
                        ..
                    },
                ) => 1 + count(al, bl) + count(ar, br),
                (Node::Leaf(..), Node::Leaf(..)) => 1,
                _ => panic!("replacement cannot change radix topology"),
            }
        }
        count(self.0.as_ref().unwrap(), other.0.as_ref().unwrap())
    }
}
impl<K: RadixKey + std::fmt::Debug, V: Clone, M: Measure<V>> MeasuredRadixIndex<K, V, M> {
    /// Build the same canonical compressed tree in one ordered pass. Each
    /// adjacent-key split closes deeper pending branches exactly once.
    pub fn from_sorted(entries: impl IntoIterator<Item = (K, V)>) -> Self {
        let mut entries = entries.into_iter();
        let Some((first, value)) = entries.next() else {
            return Self::default();
        };
        let mut previous = key(first);
        let mut node = Arc::new(Node::Leaf(first, value));
        let mut pending: Vec<(u32, Link<K, V, M>)> = Vec::new();
        for (id, value) in entries {
            let bits = key(id);
            assert!(
                bits > previous,
                "radix bulk keys must be strictly increasing"
            );
            let split = common(previous, bits);
            while pending.last().is_some_and(|(bit, _)| *bit >= split) {
                let (bit, left) = pending.pop().unwrap();
                node = Arc::new(Node::branch(bit, left, node));
            }
            pending.push((split, node));
            node = Arc::new(Node::Leaf(id, value));
            previous = bits;
        }
        while let Some((bit, left)) = pending.pop() {
            node = Arc::new(Node::branch(bit, left, node));
        }
        Self(Some(node))
    }
    pub fn insert(&mut self, id: K, value: V) -> Option<V> {
        if let Some(node) = &mut self.0 {
            Node::insert(node, id, value)
        } else {
            self.0 = Some(Arc::new(Node::Leaf(id, value)));
            None
        }
    }
    pub fn remove(&mut self, id: &K) -> Option<V> {
        self.get(id)?;
        let node = self.0.as_mut().expect("present root");
        if node.len() == 1 {
            let node = self.0.take().unwrap();
            let Node::Leaf(_, value) = Arc::unwrap_or_clone(node) else {
                unreachable!()
            };
            Some(value)
        } else {
            Some(Node::remove_present(node, id))
        }
    }
}
impl<K: RadixKey, V: PartialEq, M: Measure<V>> PartialEq for MeasuredRadixIndex<K, V, M> {
    fn eq(&self, other: &Self) -> bool {
        self.same_root(other) || (self.len() == other.len() && self.iter().eq(other.iter()))
    }
}
impl<K: RadixKey, V: Eq, M: Measure<V>> Eq for MeasuredRadixIndex<K, V, M> {}

pub struct Iter<'a, K, V, M> {
    front: Vec<&'a Node<K, V, M>>,
    back: Vec<&'a Node<K, V, M>>,
    back_root: Option<&'a Node<K, V, M>>,
    remaining: usize,
}
impl<'a, K: RadixKey, V, M: Measure<V>> Iter<'a, K, V, M> {
    fn new(root: Option<&'a Node<K, V, M>>, start: usize) -> Self {
        let len = root.map_or(0, Node::len);
        let mut front = Vec::new();
        if start == 0 {
            front.extend(root);
        } else if start < len {
            let mut cursor = root.unwrap();
            let mut skip = start;
            loop {
                match cursor {
                    Node::Leaf(..) => {
                        front.push(cursor);
                        break;
                    }
                    Node::Branch { left, right, .. } => {
                        if skip < left.len() {
                            front.push(right);
                            cursor = left;
                        } else {
                            skip -= left.len();
                            cursor = right;
                        }
                    }
                }
            }
        }
        Self {
            front,
            back: Vec::new(),
            back_root: root,
            remaining: len.saturating_sub(start),
        }
    }
}
impl<'a, K: RadixKey, V, M: Measure<V>> Iterator for Iter<'a, K, V, M> {
    type Item = (&'a K, &'a V);
    fn next(&mut self) -> Option<Self::Item> {
        if self.remaining == 0 {
            return None;
        }
        while let Some(node) = self.front.pop() {
            match node {
                Node::Leaf(id, v) => {
                    self.remaining -= 1;
                    return Some((id, v));
                }
                Node::Branch { left, right, .. } => {
                    self.front.push(right);
                    self.front.push(left);
                }
            }
        }
        unreachable!("rank iterator length")
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }
}
impl<K: RadixKey, V, M: Measure<V>> DoubleEndedIterator for Iter<'_, K, V, M> {
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.remaining == 0 {
            return None;
        }
        self.back.extend(self.back_root.take());
        while let Some(node) = self.back.pop() {
            match node {
                Node::Leaf(id, v) => {
                    self.remaining -= 1;
                    return Some((id, v));
                }
                Node::Branch { left, right, .. } => {
                    self.back.push(left);
                    self.back.push(right);
                }
            }
        }
        unreachable!("rank iterator length")
    }
}
impl<K: RadixKey, V, M: Measure<V>> ExactSizeIterator for Iter<'_, K, V, M> {}

// A compressed radix subtree represents one prefix interval. Equal prefixes
// pair children; nested prefixes pair only the containing child; disjoint
// prefixes have no shared key. Arc identity skips unchanged subtrees.
fn difference<K: RadixKey, V, M: Measure<V>>(
    a: Option<&Link<K, V, M>>,
    b: Option<&Link<K, V, M>>,
    equal: &impl Fn(&V, &V) -> bool,
    emit: &mut impl FnMut(K),
) {
    fn all<K: RadixKey, V, M: Measure<V>>(node: &Node<K, V, M>, emit: &mut impl FnMut(K)) {
        match node {
            Node::Leaf(id, _) => emit(*id),
            Node::Branch { left, right, .. } => {
                all(left, emit);
                all(right, emit);
            }
        }
    }
    match (a, b) {
        (None, None) => {}
        (Some(a), None) => all(a, emit),
        (None, Some(b)) => all(b, emit),
        (Some(a), Some(b)) => {
            if Arc::ptr_eq(a, b) {
                return;
            }
            let da = a.bit();
            let db = b.bit();
            if common(a.prefix(), b.prefix()) < da.min(db) {
                all(a, emit);
                all(b, emit);
                return;
            }
            if da == db {
                if let (
                    Node::Branch {
                        left: al,
                        right: ar,
                        ..
                    },
                    Node::Branch {
                        left: bl,
                        right: br,
                        ..
                    },
                ) = (a.as_ref(), b.as_ref())
                {
                    difference(Some(al), Some(bl), equal, emit);
                    difference(Some(ar), Some(br), equal, emit);
                } else if let (Node::Leaf(id, a), Node::Leaf(_, b)) = (a.as_ref(), b.as_ref())
                    && !equal(a, b)
                {
                    emit(*id);
                }
            } else if da < db {
                let Node::Branch { left, right: r, .. } = a.as_ref() else {
                    unreachable!()
                };
                let (inside, outside) = if right(b.prefix(), da) {
                    (r, left)
                } else {
                    (left, r)
                };
                difference(Some(inside), Some(b), equal, emit);
                all(outside, emit);
            } else {
                let Node::Branch { left, right: r, .. } = b.as_ref() else {
                    unreachable!()
                };
                let (inside, outside) = if right(a.prefix(), db) {
                    (r, left)
                } else {
                    (left, r)
                };
                difference(Some(a), Some(inside), equal, emit);
                all(outside, emit);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, collections::BTreeMap};

    fn next(seed: &mut u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    }

    #[test]
    fn ranked_iteration_and_exact_prefix_match_ordered_oracle() {
        let mut seed = 0x5ca1a000d00d1234;
        let mut index = RadixIndex::default();
        let mut expected = BTreeMap::new();
        let mut retained = Vec::new();
        let keys: Vec<_> = (0..257)
            .map(|i| match i {
                0 => 0,
                1 => u64::MAX,
                2 => 1 << 63,
                3 => (1 << 63) - 1,
                _ => next(&mut seed),
            })
            .collect();
        for step in 0..4000 {
            let key = keys[(next(&mut seed) % keys.len() as u64) as usize];
            if step % 5 == 0 {
                assert_eq!(index.remove(&key), expected.remove(&key));
            } else {
                assert_eq!(
                    index.insert(key, step % 37),
                    expected.insert(key, step % 37)
                );
            }
            assert_eq!(index.len(), expected.len());
            if step % 19 == 0 {
                let rows: Vec<_> = expected.iter().collect();
                assert_eq!(index.iter().collect::<Vec<_>>(), rows);
                assert_eq!(
                    index.iter().rev().collect::<Vec<_>>(),
                    rows.iter().rev().copied().collect::<Vec<_>>()
                );
                for (rank, (key, value)) in rows.iter().enumerate() {
                    assert_eq!(index.at_rank(rank), Some((*key, *value)));
                    assert_eq!(index.rank(**key), Some(rank));
                }
                assert!(index.at_rank(rows.len()).is_none());
                let start = (next(&mut seed) % (rows.len() as u64 + 1)) as usize;
                let mut iter = index.iter_from(start);
                let mut front = start;
                let mut back = rows.len();
                while front < back {
                    assert_eq!(iter.len(), back - front);
                    if next(&mut seed) & 1 == 0 {
                        assert_eq!(iter.next(), Some(rows[front]));
                        front += 1;
                    } else {
                        back -= 1;
                        assert_eq!(iter.next_back(), Some(rows[back]));
                    }
                }
                assert_eq!(iter.len(), 0);
                assert!(iter.next().is_none());
                assert!(iter.next_back().is_none());
                retained.push((index.clone(), expected.clone()));
            }
        }
        for (old, oracle) in &retained {
            assert_eq!(
                old.iter().collect::<Vec<_>>(),
                oracle.iter().collect::<Vec<_>>()
            );
            for (other, new) in retained.iter().step_by(7) {
                let prefix =
                    oracle.len() <= new.len() && oracle.iter().zip(new).all(|(a, b)| a == b);
                assert_eq!(old.is_prefix_of(other, |a, b| a == b), prefix);
            }
        }
        let mut forward = RadixIndex::default();
        let mut reverse = RadixIndex::default();
        for (k, v) in &expected {
            forward.insert(*k, *v);
        }
        for (k, v) in expected.iter().rev() {
            reverse.insert(*k, *v);
        }
        assert!(forward.is_prefix_of(&reverse, |a, b| a == b));
        assert!(reverse.is_prefix_of(&forward, |a, b| a == b));
    }

    #[test]
    fn exact_prefix_proof_skips_shared_subtrees_but_checks_sparse_edits() {
        let mut old = RadixIndex::default();
        for i in 0u64..10000 {
            old.insert(i * 3, i);
        }
        let mut new = old.clone();
        new.insert(30000, 10000);
        let comparisons = Cell::new(0);
        let exact = |a: &u64, b: &u64| {
            comparisons.set(comparisons.get() + 1);
            a == b
        };
        assert!(old.is_prefix_of(&new, exact));
        assert_eq!(comparisons.get(), 0);
        new.insert(5001, 991);
        assert!(!old.is_prefix_of(&new, exact));
        assert_eq!(comparisons.get(), 1);
        let mut replacement = old.clone();
        replacement.remove(&5001);
        replacement.insert(5002, 1667);
        assert!(!old.is_prefix_of(&replacement, |a, b| a == b));
        let mut inserted = old.clone();
        inserted.insert(1, 17);
        assert!(!old.is_prefix_of(&inserted, |a, b| a == b));
        let mut truncated = old.clone();
        truncated.remove(&29997);
        assert!(!old.is_prefix_of(&truncated, |a, b| a == b));
        assert!(truncated.is_prefix_of(&old, |a, b| a == b));
        let mut gap = old.clone();
        gap.remove(&5001);
        assert!(!gap.is_prefix_of(&old, |a, b| a == b));
        println!("10k append: zero leaf comparisons; one replacement: one leaf comparison");
    }

    #[test]
    fn measured_rank_matches_weighted_oracle_including_zero_weight_and_old_versions() {
        #[derive(Clone, Default, Debug, PartialEq, Eq)]
        struct Counts([usize; 2]);
        impl Measure<[usize; 2]> for Counts {
            fn leaf(v: &[usize; 2]) -> Self {
                Self(*v)
            }
            fn combine(a: Self, b: Self) -> Self {
                Self([a.0[0] + b.0[0], a.0[1] + b.0[1]])
            }
        }
        let mut index = MeasuredRadixIndex::<u64, [usize; 2], Counts>::default();
        let mut oracle = BTreeMap::new();
        let mut retained = Vec::new();
        let mut seed = 0x342418db;
        let verify = |index: &MeasuredRadixIndex<u64, [usize; 2], Counts>,
                      oracle: &BTreeMap<u64, [usize; 2]>| {
            for show in 0..2 {
                let expected: Vec<_> = oracle
                    .iter()
                    .enumerate()
                    .flat_map(|(rank, (key, value))| {
                        (0..value[show]).map(move |offset| (key, value, rank, offset))
                    })
                    .collect();
                assert_eq!(index.measure().0[show], expected.len());
                for (i, entry) in expected.iter().enumerate() {
                    assert_eq!(index.at_weighted_rank(i, |m| m.0[show]), Some(*entry));
                }
                assert!(
                    index
                        .at_weighted_rank(expected.len(), |m| m.0[show])
                        .is_none()
                );
            }
        };
        for step in 0..3000 {
            let key = (next(&mut seed) % 137) * 3;
            if step % 5 == 0 {
                assert_eq!(index.remove(&key), oracle.remove(&key));
            } else {
                let value = [
                    (next(&mut seed) % 3) as usize,
                    (next(&mut seed) % 4) as usize,
                ];
                assert_eq!(index.insert(key, value), oracle.insert(key, value));
            }
            if step % 23 == 0 {
                verify(&index, &oracle);
                retained.push((index.clone(), oracle.clone()));
            }
        }
        for (old, expected) in retained {
            verify(&old, &expected);
            let bulk = MeasuredRadixIndex::from_sorted(expected.iter().map(|(k, v)| (*k, *v)));
            verify(&bulk, &expected);
            assert!(old.is_prefix_of(&bulk, |a, b| a == b));
            assert!(bulk.is_prefix_of(&old, |a, b| a == b));
            let mut changed = 0;
            old.changed(&bulk, |a, b| a == b, |_| changed += 1);
            assert_eq!(changed, 0);
        }
    }
}
