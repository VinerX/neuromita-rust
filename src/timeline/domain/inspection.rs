//! A diagnostic selection never changes the active branch or grants write access.
use super::{BranchId, CharacterOwner, KnownEvent, TimelineError};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct EventTarget {
    pub branch: BranchId,
    pub owner: CharacterOwner,
    pub epoch: Option<u64>,
}

#[derive(Debug, Clone, Copy)]
pub struct EventSource {
    pub target: EventTarget,
    pub through: u64,
    pub hardcore: bool,
}

#[derive(Debug)]
pub struct EventCatalog {
    pub sources: Vec<EventSource>,
    pub selected: EventSource,
    pub active_branch: BranchId,
}

impl EventCatalog {
    pub(crate) fn resolve(
        mut sources: Vec<EventSource>,
        active_branch: BranchId,
        requested: Option<EventTarget>,
    ) -> Result<Self, TimelineError> {
        sources.sort_by_key(|s| {
            (
                s.target.branch != active_branch,
                s.target.owner.session().0,
                s.target.branch.0,
                !s.target.owner.is_primary(),
                s.target.owner.actor().0,
            )
        });
        let selected = sources
            .iter()
            .copied()
            .find(|source| match requested {
                Some(target) => source.target == target,
                None => source.target.branch == active_branch && source.target.owner.is_primary(),
            })
            .ok_or(TimelineError::Conflict)?;
        Ok(Self {
            sources,
            selected,
            active_branch,
        })
    }
}

/// A branch marker is not a character observation. Never read world data into it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckpointMarker {
    pub event: crate::identity::EventId,
    pub branch: BranchId,
    pub sequence: u64,
}

pub struct EventInspection {
    pub checkpoints: Vec<CheckpointMarker>,
    pub catalog: EventCatalog,
    pub events: Vec<KnownEvent>,
}
