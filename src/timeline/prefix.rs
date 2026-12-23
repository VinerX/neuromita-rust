use super::{
    ContextAnchor,
    domain::{BranchId, SessionId, TimelineError, TimelineFact},
};
use crate::identity::EventId;

/// Identity of a committed prefix, not a row-count heuristic. Timeline branch
/// lineage is immutable and all canonical writers append facts; a fork creates
/// a new branch identity. The physical boundary is checked against the repository
/// before extending a previously observed prefix. Raw out-of-protocol database
/// rewrites are not Timeline operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CommittedPrefix {
    pub(crate) anchor: ContextAnchor,
    session: SessionId,
    boundary: Option<(BranchId, EventId)>,
}

impl CommittedPrefix {
    fn from_boundary(
        session: SessionId,
        anchor: ContextAnchor,
        boundary: Option<&TimelineFact>,
    ) -> Result<Self, TimelineError> {
        let boundary = match (anchor.through, boundary) {
            (0, None) => None,
            (position, Some(fact))
                if position != 0 && fact.sequence == position && fact.session_id == session =>
            {
                Some((fact.branch_id, fact.draft.id))
            }
            _ => {
                return Err(TimelineError::Invalid(
                    "committed prefix boundary is missing or inconsistent",
                ));
            }
        };
        Ok(Self {
            anchor,
            session,
            boundary,
        })
    }

    pub(super) fn read(
        session: SessionId,
        anchor: ContextAnchor,
        mut read: impl FnMut(u64, u64, usize) -> Result<Vec<TimelineFact>, TimelineError>,
    ) -> Result<Self, TimelineError> {
        if anchor.through == 0 {
            return Self::from_boundary(session, anchor, None);
        }
        let facts = read(anchor.through - 1, anchor.through, 1)?;
        Self::from_boundary(session, anchor, facts.first())
    }

    pub(super) fn certifies_extension(
        self,
        session: SessionId,
        anchor: ContextAnchor,
        read: impl FnMut(u64, u64, usize) -> Result<Vec<TimelineFact>, TimelineError>,
    ) -> Result<bool, TimelineError> {
        if self.session != session
            || self.anchor.branch_id != anchor.branch_id
            || self.anchor.through > anchor.through
        {
            return Ok(false);
        }
        Ok(self == Self::read(session, self.anchor, read)?)
    }
}

pub(crate) struct ProjectionPrefixRead {
    pub(crate) prefix: CommittedPrefix,
    pub(crate) extends: bool,
    pub(crate) facts: Vec<TimelineFact>,
}

pub(super) fn read_projection_prefix(
    session: SessionId,
    anchor: ContextAnchor,
    previous: Option<CommittedPrefix>,
    mut read: impl FnMut(u64, u64, usize) -> Result<Vec<TimelineFact>, TimelineError>,
) -> Result<ProjectionPrefixRead, TimelineError> {
    let extends = match previous {
        Some(previous) => previous.certifies_extension(session, anchor, &mut read)?,
        None => false,
    };
    let after = if extends {
        previous.expect("certified prefix").anchor.through
    } else {
        0
    };
    let facts = read(after, anchor.through, i64::MAX as usize)?;
    if u64::try_from(facts.len()).ok() != Some(anchor.through - after)
        || facts.iter().enumerate().any(|(index, fact)| {
            fact.sequence != after + index as u64 + 1 || fact.session_id != session
        })
    {
        return Err(TimelineError::Invalid("committed prefix is not contiguous"));
    }
    let prefix = if extends && facts.is_empty() {
        previous.expect("certified prefix")
    } else {
        CommittedPrefix::from_boundary(session, anchor, facts.last())?
    };
    Ok(ProjectionPrefixRead {
        prefix,
        extends,
        facts,
    })
}
