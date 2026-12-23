//! Read-only, paged graph projection of an existing character memory snapshot.
use crate::{
    character::CharacterMemorySnapshot,
    memory::{MemoryId, MemoryRelation},
};
use std::collections::{BTreeMap, BTreeSet};

pub const PAGE_EDGES: usize = 8;
const SOURCE_LIMIT: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GraphSource {
    pub id: MemoryId,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphEdge {
    pub relation: MemoryRelation,
    pub explicit: bool,
    pub sources: Vec<GraphSource>,
    pub source_count: usize,
}

#[derive(Debug)]
pub struct GraphPage {
    pub edges: Vec<GraphEdge>,
    pub total_edges: usize,
    pub total_nodes: usize,
    pub matching_edges: usize,
    pub offset: usize,
    pub next_offset: Option<usize>,
}

#[derive(Default)]
struct Evidence {
    explicit: bool,
    sources: Vec<GraphSource>,
    count: usize,
}

impl GraphPage {
    pub fn from_snapshot(
        snapshot: &CharacterMemorySnapshot,
        as_of: u64,
        query: &str,
        focus: Option<&str>,
        offset: usize,
    ) -> Self {
        let available: BTreeSet<_> = snapshot
            .records()
            .iter()
            .filter(|r| r.available_at(as_of))
            .map(|r| r.id)
            .collect();
        let mut edges = BTreeMap::<&MemoryRelation, Evidence>::new();
        for relation in snapshot.explicit_relations() {
            edges.entry(relation).or_default().explicit = true;
        }
        for link in snapshot.extracted_relations() {
            if !available.contains(&link.source)
                || snapshot.source_revision(link.source) != Some(link.source_revision)
            {
                continue;
            }
            let evidence = edges.entry(&link.relation).or_default();
            evidence.count += 1;
            if evidence.sources.len() < SOURCE_LIMIT {
                evidence.sources.push(GraphSource {
                    id: link.source,
                    revision: link.source_revision,
                });
            }
        }
        let nodes: BTreeSet<_> = edges.keys().flat_map(|r| [&r.subject, &r.object]).collect();
        let total_nodes = nodes.len();
        let total_edges = edges.len();
        let query = query.trim().to_lowercase();
        let mut matches = edges.into_iter().filter(|(r, _)| {
            focus.is_none_or(|f| f == r.subject || f == r.object)
                && (query.is_empty()
                    || [&r.subject, &r.predicate, &r.object]
                        .iter()
                        .any(|v| v.to_lowercase().contains(&query)))
        });
        let mut page = Vec::new();
        let mut matching_edges = 0;
        for (relation, evidence) in matches.by_ref() {
            if matching_edges >= offset && page.len() < PAGE_EDGES {
                page.push(GraphEdge {
                    relation: relation.clone(),
                    explicit: evidence.explicit,
                    sources: evidence.sources,
                    source_count: evidence.count,
                });
            }
            matching_edges += 1;
        }
        if offset > 0 && page.is_empty() {
            return Self::from_snapshot(snapshot, as_of, &query, focus, 0);
        }
        let end = offset + page.len();
        Self {
            edges: page,
            total_edges,
            total_nodes,
            matching_edges,
            offset,
            next_offset: (end < matching_edges).then_some(end),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        character::CharacterId,
        memory::{
            CharacterMemories, ExtractedRelations, MemoryChange, MemoryPriority, MemoryRecord,
            MemoryState,
        },
        timeline::{ContextAnchor, domain::BranchId, selection::TimelineSelection},
    };
    use uuid::Uuid;

    fn relation(subject: &str, predicate: &str, object: &str) -> MemoryRelation {
        MemoryRelation {
            subject: subject.into(),
            predicate: predicate.into(),
            object: object.into(),
        }
    }
    fn snapshot(book: &CharacterMemories) -> CharacterMemorySnapshot {
        let branch = Uuid::new_v4();
        CharacterMemorySnapshot {
            character: CharacterId::Kind,
            anchor: ContextAnchor {
                branch_id: branch,
                through: 0,
            },
            records: book.all(),
            relations: book.relations(),
            explicit_relations: book.explicit_relations().cloned().collect(),
            extracted_relations: book.extracted_relations_at(0),
            memory_revision: None,
            context_epoch: 0,
            source_revisions: book.source_revisions(),
            selection: TimelineSelection {
                branch_id: BranchId(branch),
                generation: 1,
            },
        }
    }
    fn source(
        book: &mut CharacterMemories,
        n: u128,
        expiry: Option<u64>,
        relations: Vec<MemoryRelation>,
    ) -> MemoryId {
        let id = MemoryId(Uuid::from_u128(n));
        let mut r = MemoryRecord::fact(id, MemoryPriority::Normal, format!("source {n}"));
        r.expires_at_unix_ms = expiry;
        book.apply_committed(&MemoryChange::Upsert(r)).unwrap();
        book.apply_committed(&MemoryChange::ReplaceExtractedRelations(
            ExtractedRelations {
                source: id,
                source_revision: book.source_revision(id).unwrap(),
                relations,
            },
        ))
        .unwrap();
        id
    }
    #[test]
    fn graph_preserves_dual_evidence_and_excludes_expired_forgotten_and_stale_sources() {
        let mut book = CharacterMemories::default();
        let dual = relation("Мита", "знает", "Игрок");
        let derived = relation("Игрок", "любит", "Чай");
        let expired_only = relation("Мита", "посетила", "Магазин");
        let forgotten_only = relation("Мита", "помнит", "Секрет");
        let stale_only = relation("Мита", "видела", "Старое");
        book.apply_committed(&MemoryChange::UpsertRelation(dual.clone()))
            .unwrap();
        let active = source(&mut book, 1, None, vec![dual.clone(), derived.clone()]);
        source(&mut book, 2, Some(10), vec![dual.clone(), expired_only]);
        let forgotten = source(&mut book, 3, None, vec![forgotten_only]);
        let stale = source(&mut book, 4, None, vec![stale_only]);
        let mut record = book.get(forgotten).unwrap().clone();
        record.state = MemoryState::Forgotten;
        book.apply_committed(&MemoryChange::Upsert(record)).unwrap();
        let mut record = book.get(stale).unwrap().clone();
        record.content = "changed".into();
        book.apply_committed(&MemoryChange::Upsert(record)).unwrap();
        let s = snapshot(&book);
        assert_eq!(s.relations().len(), 3); // Untimed administrative snapshot still includes the expired relation.
        let page = GraphPage::from_snapshot(&s, 10, "", None, 0);
        assert_eq!(
            (page.total_edges, page.total_nodes, page.matching_edges),
            (2, 3, 2)
        );
        let edge = page.edges.iter().find(|e| e.relation == dual).unwrap();
        assert!(edge.explicit);
        assert_eq!(
            edge.sources,
            vec![GraphSource {
                id: active,
                revision: book.source_revision(active).unwrap()
            }]
        );
        let edge = page.edges.iter().find(|e| e.relation == derived).unwrap();
        assert!(!edge.explicit);
        assert_eq!(edge.source_count, 1);
        let page = GraphPage::from_snapshot(&s, 10, "ЛЮБИТ", Some("Игрок"), 0);
        assert_eq!(page.matching_edges, 1);
        assert_eq!(page.edges[0].relation, derived);
        assert!(
            GraphPage::from_snapshot(&s, 10, "", Some("Секрет"), 0)
                .edges
                .is_empty()
        );
        assert_eq!(GraphPage::from_snapshot(&s, 0, "", None, 0).total_edges, 3);
    }
    #[test]
    fn graph_pages_exact_unique_relations_and_discloses_source_limit() {
        let mut book = CharacterMemories::default();
        let shared = relation("a", "has", "shared");
        for n in 1..=35 {
            source(&mut book, n, None, vec![shared.clone()]);
        }
        for i in 0..19 {
            book.apply_committed(&MemoryChange::UpsertRelation(relation(
                "a",
                "has",
                &format!("node {i:02}"),
            )))
            .unwrap();
        }
        let s = snapshot(&book);
        let mut offset = 0;
        let mut all = BTreeSet::new();
        loop {
            let p = GraphPage::from_snapshot(&s, 0, "", Some("a"), offset);
            assert_eq!(p.matching_edges, 20);
            assert!(p.edges.len() <= PAGE_EDGES);
            for e in p.edges {
                if e.relation == shared {
                    assert_eq!(e.source_count, 35);
                    assert_eq!(e.sources.len(), SOURCE_LIMIT);
                }
                assert!(all.insert(e.relation));
            }
            if let Some(next) = p.next_offset {
                offset = next;
            } else {
                break;
            }
        }
        assert_eq!(all.len(), 20);
        assert_eq!(GraphPage::from_snapshot(&s, 0, "", None, 1000).offset, 0);
    }
}
