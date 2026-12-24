//! Read all metadata and one actor view in the same SQLite snapshot.
use super::super::{
    Connection, IndexedWorld, SqliteTimelineRepository, actor_from_row, parse_u64, parse_uuid,
    views::RepositoryView,
};
use super::{instances, pending};
use crate::identity::{BranchId, CharacterId, SessionId};
use crate::timeline::domain::{
    TimelineError,
    inspection::{CheckpointMarker, EventCatalog, EventInspection, EventSource, EventTarget},
};

fn sources(
    db: &Connection,
    character: CharacterId,
    only: Option<BranchId>,
) -> Result<Vec<EventSource>, TimelineError> {
    let branch_filter = only.map(|id| id.0.to_string()).unwrap_or_default();
    let rows=db.query(
        "SELECT b.branch_id,b.session_id,b.head_sequence,coalesce(h.branch_id,''),
                a.actor_id,a.template,a.role,coalesce(i.epoch,''),coalesce(i.private_head,0)
         FROM timeline_branches b
         JOIN timeline_actors a ON a.session_id=b.session_id AND a.template=?
         LEFT JOIN timeline_unity_hardcore_runs h ON h.session_id=b.session_id
         LEFT JOIN timeline_unity_hardcore_actors i ON i.session_id=b.session_id AND i.owner_id=a.actor_id
         WHERE (?='' OR b.branch_id=?) AND (h.branch_id IS NULL OR h.branch_id=b.branch_id)
           AND (a.role='primary' OR (?='' AND h.branch_id IS NOT NULL AND i.owner_id IS NOT NULL))",
        &[character.as_str(), &branch_filter, &branch_filter, &branch_filter],
    )?;
    rows.into_iter()
        .map(|row| {
            let branch = BranchId(parse_uuid(&row[0])?);
            let session = SessionId(parse_uuid(&row[1])?);
            let owner = actor_from_row(session, &row[4..7])?;
            let epoch = (!row[7].is_empty())
                .then(|| parse_u64(&row[7]))
                .transpose()?;
            let through = parse_u64(if owner.is_primary() { &row[2] } else { &row[8] })?;
            Ok(EventSource {
                target: EventTarget {
                    branch,
                    owner,
                    epoch,
                },
                through,
                hardcore: !row[3].is_empty(),
            })
        })
        .collect()
}

impl IndexedWorld<'_> {
    fn inspection_checkpoints(
        &self,
        character: CharacterId,
    ) -> Result<Vec<CheckpointMarker>, TimelineError> {
        let reset = self
            .max_position("timeline_resets", character, None)?
            .unwrap_or(0);
        let kind = super::super::encode(&crate::timeline::domain::EventKind::Checkpoint)?;
        let mut markers = Vec::new();
        for (branch, through) in &self.lineage {
            if *through <= reset {
                continue;
            }
            let rows = self.connection.query(
                "SELECT k.sequence,k.event_id FROM timeline_fact_keys k
                 WHERE k.branch_id=? AND k.sequence>? AND k.sequence<=? AND k.kind_json=?
                   AND NOT EXISTS (SELECT 1 FROM timeline_observers o
                                   WHERE o.branch_id=k.branch_id AND o.sequence=k.sequence)",
                &[
                    &branch.0.to_string(),
                    &reset.to_string(),
                    &through.to_string(),
                    &kind,
                ],
            )?;
            for row in rows {
                markers.push(CheckpointMarker {
                    event: crate::identity::EventId(parse_uuid(&row[1])?),
                    branch: *branch,
                    sequence: parse_u64(&row[0])?,
                });
            }
        }
        Ok(markers)
    }
}

impl SqliteTimelineRepository {
    pub(in crate::timeline::storage::sqlite) fn read_event_inspection(
        &self,
        character: CharacterId,
        active: BranchId,
        requested: Option<EventTarget>,
    ) -> Result<EventInspection, TimelineError> {
        self.read_snapshot(|db| {
            if self.view_selection(db)?.map(|s| s.branch_id) != Some(active)
                || pending(db)?.is_some()
            {
                return Err(TimelineError::ConcurrentWrite);
            }
            let only = (self.view != RepositoryView::Main).then_some(active);
            let catalog = EventCatalog::resolve(sources(db, character, only)?, active, requested)?;
            let target = catalog.selected.target;
            let bound = Some(catalog.selected.through);
            let binding = if catalog.selected.hardcore {
                instances::validated_bindings(db, target.owner.session())?
                    .into_iter()
                    .find(|b| b.owner == target.owner)
            } else {
                None
            };
            if binding.as_ref().map(|b| b.epoch) != target.epoch {
                return Err(TimelineError::Conflict);
            }
            let mut checkpoints = Vec::new();
            let events = if target.owner.is_primary() {
                let world = IndexedWorld::through(db, target.branch, bound)?;
                if self.view == RepositoryView::Main {
                    checkpoints = world.inspection_checkpoints(character)?;
                }
                world.view(character)?
            } else {
                let binding = binding.ok_or(TimelineError::Conflict)?;
                instances::load(db, target.branch, &binding)?.view(
                    target.branch,
                    character,
                    bound,
                )?
            };
            Ok(EventInspection {
                catalog,
                events,
                checkpoints,
            })
        })
    }
}
