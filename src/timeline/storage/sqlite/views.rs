use super::*;

pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS timeline_last_sandbox(
    slot INTEGER PRIMARY KEY CHECK(slot=1),
    branch_id TEXT NOT NULL REFERENCES timeline_branches(branch_id) ON DELETE CASCADE
);
";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RepositoryView {
    Main,
    Sandbox,
    Hardcore(BranchId),
}

fn is_sandbox(db: &Connection, branch: BranchId) -> Result<bool, TimelineError> {
    let session = branch_info(db, branch)?.session_id;
    Ok(db
        .query(
            "SELECT 1 FROM timeline_unity_hardcore_runs WHERE session_id=?",
            &[&session.0.to_string()],
        )?
        .is_empty())
}

pub(super) fn guard_branch_change(db: &Connection, branch: BranchId) -> Result<(), TimelineError> {
    unity_sessions::ensure_ready(db)?;
    if !is_sandbox(db, branch)? {
        return Err(TimelineError::Conflict);
    }
    if let Some(active) = read_selection(db)?
        && active.branch_id != branch
        && !is_sandbox(db, active.branch_id)?
    {
        return Err(TimelineError::Conflict);
    }
    Ok(())
}

pub(super) fn remember_sandbox(db: &Connection, branch: BranchId) -> Result<(), TimelineError> {
    if is_sandbox(db, branch)? {
        db.write(
            "INSERT INTO timeline_last_sandbox(slot,branch_id) VALUES(1,?)
             ON CONFLICT(slot) DO UPDATE SET branch_id=excluded.branch_id",
            &[&branch.0.to_string()],
        )?;
    }
    Ok(())
}

fn sandbox_branch(db: &Connection, active: BranchId) -> Result<BranchId, TimelineError> {
    if is_sandbox(db, active)? {
        return Ok(active);
    }
    let saved = db.query("SELECT branch_id FROM timeline_last_sandbox", &[])?;
    let branch = if let Some(row) = saved.first() {
        BranchId(parse_uuid(&row[0])?)
    } else {
        // Databases opened mid-run before the sandbox pointer was introduced.
        let rows = db.query(
            "SELECT b.branch_id FROM timeline_unity_transitions t
             JOIN timeline_branches b ON b.branch_id=json_extract(t.receipt_json,'$.source.branch')
             LEFT JOIN timeline_unity_hardcore_runs h ON h.session_id=b.session_id
             WHERE h.session_id IS NULL AND json_extract(t.receipt_json,'$.state') IN ('committed','complete')
             ORDER BY json_extract(t.receipt_json,'$.staged_generation') DESC LIMIT 1",
            &[],
        )?;
        BranchId(parse_uuid(
            &rows.first().ok_or(TimelineError::NotFound)?[0],
        )?)
    };
    if !is_sandbox(db, branch)? {
        return Err(TimelineError::Conflict);
    }
    Ok(branch)
}

impl SqliteTimelineRepository {
    pub(in crate::timeline) fn is_sandbox_view(&self) -> bool {
        self.view == RepositoryView::Sandbox
    }

    pub(super) fn require_main(&self) -> Result<(), TimelineError> {
        if self.view != RepositoryView::Main {
            return Err(TimelineError::Conflict);
        }
        Ok(())
    }

    pub(in crate::timeline) fn sandbox_repository(&self) -> Result<Self, TimelineError> {
        self.require_main()?;
        Ok(Self {
            view: RepositoryView::Sandbox,
            ..self.clone()
        })
    }

    pub(in crate::timeline) fn hardcore_repository(&self) -> Result<Option<Self>, TimelineError> {
        self.read_snapshot(|db| {
            let rows = db.query(
                "SELECT branch_id FROM timeline_unity_hardcore_runs ORDER BY rowid DESC LIMIT 1",
                &[],
            )?;
            let Some(row) = rows.first() else {
                return Ok(None);
            };
            Ok(Some(Self {
                view: RepositoryView::Hardcore(BranchId(parse_uuid(&row[0])?)),
                ..self.clone()
            }))
        })
    }

    pub(super) fn view_selection(
        &self,
        db: &Connection,
    ) -> Result<Option<TimelineSelection>, TimelineError> {
        let Some(mut selection) = read_selection(db)? else {
            return Ok(None);
        };
        selection.branch_id = match self.view {
            RepositoryView::Main => selection.branch_id,
            RepositoryView::Sandbox => sandbox_branch(db, selection.branch_id)?,
            RepositoryView::Hardcore(branch) => branch,
        };
        Ok(Some(selection))
    }

    // The global generation fences turns across both handoffs, including ABA.
    // Append and dispatch call this inside their own BEGIN IMMEDIATE transaction.
    pub(super) fn write_selection(
        &self,
        db: &Connection,
        scope: WriteScope,
    ) -> Result<Option<TimelineSelection>, TimelineError> {
        match self.view {
            RepositoryView::Hardcore(_) => return Err(TimelineError::Conflict),
            RepositoryView::Sandbox => {
                unity_sessions::ensure_ready(db)?;
                let active = read_selection(db)?.ok_or(TimelineError::NotFound)?;
                if is_sandbox(db, active.branch_id)? {
                    return Err(TimelineError::ConcurrentWrite);
                }
            }
            RepositoryView::Main => match scope {
                WriteScope::Gameplay => unity_sessions::guard_gameplay(db)?,
                WriteScope::Sandbox => unity_sessions::guard_sandbox_write(db)?,
            },
        }
        self.view_selection(db)
    }
}
