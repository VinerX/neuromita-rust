//! Private virtual dialogue is a Sandbox checkpoint participant, not Mita knowledge.
//! The empty checkpoint key denotes the live head. Checkpoint rows are immutable.
use super::*;

fn check(connection: &Connection, expected: TimelineSelection) -> Result<String, TimelineError> {
    guard_gameplay(connection)?;
    if current_selection(connection)? != expected {
        return Err(TimelineError::ConcurrentWrite);
    }
    let branch = branch_info(connection, expected.branch_id)?;
    if hardcore_run(connection, branch.session_id)?.is_some() {
        return Err(invalid("Cartridges require a Sandbox"));
    }
    Ok(expected.branch_id.0.to_string())
}

pub(super) fn checkpoint(
    connection: &Connection,
    branch: BranchId,
    event: EventId,
) -> Result<(), TimelineError> {
    connection.write(
        "INSERT INTO timeline_unity_cartridges(branch_id,checkpoint_id,character_id,lines_json)
         SELECT branch_id,?,character_id,lines_json FROM timeline_unity_cartridges
         WHERE branch_id=? AND checkpoint_id=''",
        &[&event.0.to_string(), &branch.0.to_string()],
    )
}

pub(super) fn inherit(
    connection: &Connection,
    source: &Checkpoint,
    target: BranchId,
) -> Result<(), TimelineError> {
    connection.write(
        "INSERT INTO timeline_unity_cartridges(branch_id,checkpoint_id,character_id,lines_json)
         SELECT ?,'',character_id,lines_json FROM timeline_unity_cartridges
         WHERE branch_id=? AND checkpoint_id=?",
        &[
            &target.0.to_string(),
            &source.branch.0.to_string(),
            &source.event.0.to_string(),
        ],
    )
}

impl SqliteTimelineRepository {
    pub(in crate::timeline) fn cartridge_histories(
        &self,
        selection: TimelineSelection,
    ) -> Result<Value, TimelineError> {
        self.read_snapshot(|connection| {
            let branch = check(connection, selection)?;
            let mut histories = json!({});
            for row in connection.query(
                "SELECT character_id,lines_json FROM timeline_unity_cartridges WHERE branch_id=? AND checkpoint_id=''",
                &[&branch],
            )? {
                histories[&row[0]] = decode(&row[1])?;
            }
            Ok(histories)
        })
    }

    pub(in crate::timeline) fn commit_cartridge(
        &self,
        selection: TimelineSelection,
        character: &str,
        previous: &Value,
        next: &Value,
    ) -> Result<(), TimelineError> {
        let connection = self.connection()?;
        connection.exec("BEGIN IMMEDIATE")?;
        let result = (|| {
            let branch = check(&connection, selection)?;
            let rows = connection.query(
                "SELECT lines_json FROM timeline_unity_cartridges WHERE branch_id=? AND checkpoint_id='' AND character_id=?",
                &[&branch, character],
            )?;
            let saved: Value = match rows.as_slice() {
                [] => json!([]),
                [row] => decode(&row[0])?,
                _ => return Err(TimelineError::Conflict),
            };
            if &saved != previous {
                return Err(TimelineError::ConcurrentWrite);
            }
            connection.write(
                "INSERT INTO timeline_unity_cartridges(branch_id,checkpoint_id,character_id,lines_json)
                 VALUES(?,'',?,?) ON CONFLICT(branch_id,checkpoint_id,character_id)
                 DO UPDATE SET lines_json=excluded.lines_json",
                &[&branch, character, &encode(next)?],
            )
        })();
        match result {
            Ok(()) => connection.exec("COMMIT"),
            Err(error) => {
                connection.exec("ROLLBACK")?;
                Err(error)
            }
        }
    }
}
