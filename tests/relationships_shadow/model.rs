use std::collections::BTreeMap;

use neuromita::timeline::{EventId, domain::ActorKey};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum SubjectId {
    Player,
    Character(ActorKey),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Disposition {
    Trust,
    Attachment,
    Boundary,
    Expectation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum CurrentRelationshipState {
    Tension,
    Resentment,
    Contact,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Experience {
    Promise,
    BrokenTrust,
    Conflict,
    Reconciliation,
    SharedExperience,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Uncertainty {
    Possible,
    Likely,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Change {
    Experienced(Experience),
    Disposition(Disposition, String),
    Current(CurrentRelationshipState, String),
    Belief {
        claim: String,
        uncertainty: Uncertainty,
    },
}

impl Change {
    pub fn is_valid(&self) -> bool {
        match self {
            Self::Experienced(_) => true,
            Self::Disposition(_, text)
            | Self::Current(_, text)
            | Self::Belief { claim: text, .. } => !text.trim().is_empty(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipEffect {
    pub subject: SubjectId,
    pub cause: EventId,
    pub change: Change,
}

#[derive(Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    pub reply: EventId,
    pub cause: EventId,
    pub change: Change,
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct Relationship {
    pub history: Vec<HistoryEntry>,
    pub disposition: BTreeMap<Disposition, String>,
    pub current: BTreeMap<CurrentRelationshipState, String>,
    pub legacy_metrics: BTreeMap<String, Value>,
}

impl Relationship {
    pub fn beliefs(&self) -> impl Iterator<Item = (EventId, &str, Uncertainty)> {
        self.history.iter().filter_map(|entry| match &entry.change {
            Change::Belief { claim, uncertainty } => {
                Some((entry.cause, claim.as_str(), *uncertainty))
            }
            _ => None,
        })
    }

    pub(super) fn record(&mut self, entry: HistoryEntry) {
        match &entry.change {
            Change::Disposition(key, text) => {
                self.disposition.insert(*key, text.clone());
            }
            Change::Current(key, text) => {
                self.current.insert(*key, text.clone());
            }
            Change::Experienced(_) | Change::Belief { .. } => {}
        }
        self.history.push(entry);
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct RelationshipContext {
    owner: ActorKey,
    relations: BTreeMap<SubjectId, Relationship>,
    passthrough: BTreeMap<String, Value>,
    pub(super) counters: Option<super::legacy::Counters>,
}

impl RelationshipContext {
    pub(super) fn new(owner: ActorKey) -> Self {
        Self {
            owner,
            relations: BTreeMap::new(),
            passthrough: BTreeMap::new(),
            counters: None,
        }
    }

    pub fn owner(&self) -> ActorKey {
        self.owner
    }

    pub fn relationship(&self, subject: SubjectId) -> Option<&Relationship> {
        self.relations.get(&subject)
    }

    pub fn legacy(&self) -> BTreeMap<&str, &Value> {
        self.passthrough
            .iter()
            .chain(
                self.relations
                    .values()
                    .flat_map(|r| r.legacy_metrics.iter()),
            )
            .map(|(key, value)| (key.as_str(), value))
            .collect()
    }

    pub(super) fn bindings(&self) -> BTreeMap<String, SubjectId> {
        self.relations
            .iter()
            .flat_map(|(id, rel)| {
                rel.legacy_metrics
                    .keys()
                    .map(move |name| (name.clone(), *id))
            })
            .collect()
    }

    pub(super) fn relation_mut(&mut self, subject: SubjectId) -> &mut Relationship {
        self.relations.entry(subject).or_default()
    }

    pub(super) fn seed(&mut self, name: String, value: Value, subject: Option<SubjectId>) {
        let target = match subject {
            Some(id) => &mut self.relation_mut(id).legacy_metrics,
            None => &mut self.passthrough,
        };
        target.insert(name, value);
    }
}
