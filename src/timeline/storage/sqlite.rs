use std::path::{Path, PathBuf};

use serde_json::Value;
use uuid::Uuid;

use crate::identity::{CharacterId, EventId};
use crate::timeline::domain::{
    ActorId, ActorKey, ActorRole, AppendGuard, Branch, BranchId, BranchInfo, CharacterOwner,
    EventDraft, EventKind, KnownEvent, Receipt, SessionId, SessionProvenance, TimelineError,
    TimelineFact, TimelineRepository, TimelineStore, WorldLookup,
};
use crate::timeline::selection::{
    SessionWorkspace, TimelineSelection, TimelineSelectionRepository, TimelineTurn,
};
use crate::timeline::{
    ContextAnchor, ContextReadVersion, KnowledgeDispatchSource, PersistentTimelineObservation,
    RegenerateAdmissionReceipt,
    context_summary::{ContextSummary, ContextSummaryCache, IndexedContext},
    prefix::{self, CommittedPrefix, ProjectionPrefixRead},
};

mod backup;
mod maintenance;
mod native;
mod views;
use views::RepositoryView;
#[cfg(test)]
mod hardcore_instances_tests;
mod unity_sessions;
pub use backup::{VerifiedTimelineBackup, VerifiedTimelineRestore};
pub use maintenance::{DerivedIndexDrift, DerivedIndexPreview};
use native::Connection;

enum ForkAnchor<'a> {
    Checkpoint(EventId),
    PlayerInput(EventId, CharacterId),
    Regenerate(&'a RegenerateAdmissionReceipt),
}

const SCHEMA_VERSION: &str = "4";

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS timeline_schema(version INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS timeline_revision(
    slot INTEGER PRIMARY KEY CHECK(slot=1),
    revision INTEGER NOT NULL CHECK(revision>=0)
);
INSERT OR IGNORE INTO timeline_revision(slot,revision) VALUES(1,0);
CREATE TABLE IF NOT EXISTS timeline_session_provenance(
    session_id TEXT PRIMARY KEY,
    metadata_json TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS timeline_actors(
    ordinal INTEGER PRIMARY KEY,
    actor_id TEXT NOT NULL UNIQUE,
    session_id TEXT NOT NULL,
    template TEXT NOT NULL,
    role TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS timeline_actors_by_session
    ON timeline_actors(session_id, ordinal);
CREATE UNIQUE INDEX IF NOT EXISTS timeline_primary_actor
    ON timeline_actors(session_id, template) WHERE role = 'primary';
CREATE TABLE IF NOT EXISTS timeline_branches(
    branch_id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL,
    parent_id TEXT,
    fork_sequence INTEGER NOT NULL,
    head_sequence INTEGER NOT NULL,
    checkpoint_id TEXT
);
CREATE UNIQUE INDEX IF NOT EXISTS timeline_session_roots
    ON timeline_branches(session_id) WHERE parent_id IS NULL;
CREATE INDEX IF NOT EXISTS timeline_session_child_branches
    ON timeline_branches(session_id,branch_id) WHERE parent_id IS NOT NULL;
CREATE TABLE IF NOT EXISTS timeline_events(
    branch_id TEXT NOT NULL,
    sequence INTEGER NOT NULL,
    fact_json TEXT NOT NULL,
    PRIMARY KEY(branch_id, sequence),
    FOREIGN KEY(branch_id) REFERENCES timeline_branches(branch_id)
);
CREATE INDEX IF NOT EXISTS timeline_regenerate_events_by_request
    ON timeline_events(branch_id, json_extract(fact_json,'$.draft.payload.request_id'), sequence)
    WHERE json_extract(fact_json,'$.draft.payload.request_id') IS NOT NULL;
CREATE INDEX IF NOT EXISTS timeline_retrieved_facts
    ON timeline_events(branch_id, json_extract(fact_json,'$.draft.actor'), sequence)
    WHERE json_extract(fact_json,'$.draft.kind')='CharacterMessage'
      AND json_type(fact_json,'$.draft.payload.retrieved_facts')='array';
CREATE INDEX IF NOT EXISTS timeline_context_actor_kind
    ON timeline_events(branch_id, json_extract(fact_json,'$.draft.actor'),
        json_extract(fact_json,'$.draft.kind'), sequence)
    WHERE json_extract(fact_json,'$.draft.actor') IS NOT NULL;
CREATE INDEX IF NOT EXISTS timeline_regenerate_markers_by_character
    ON timeline_events(json_extract(fact_json,'$.draft.payload.regenerate_admission.character'),branch_id,sequence)
    WHERE json_extract(fact_json,'$.draft.payload.regenerate_admission.character') IS NOT NULL;
CREATE INDEX IF NOT EXISTS timeline_regenerate_markers_by_request
    ON timeline_events(json_extract(fact_json,'$.draft.payload.regenerate_admission.request'),branch_id,sequence)
    WHERE json_extract(fact_json,'$.draft.payload.regenerate_admission.request') IS NOT NULL;
CREATE INDEX IF NOT EXISTS timeline_same_branch_regenerate_by_request
    ON timeline_events(json_extract(fact_json,'$.draft.payload.same_branch_regenerate_admission.request'),branch_id,sequence)
    WHERE json_extract(fact_json,'$.draft.payload.same_branch_regenerate_admission.request') IS NOT NULL;
CREATE TABLE IF NOT EXISTS timeline_observers(
    branch_id TEXT NOT NULL,
    sequence INTEGER NOT NULL,
    character_id TEXT NOT NULL,
    PRIMARY KEY(branch_id, sequence, character_id),
    FOREIGN KEY(branch_id,sequence) REFERENCES timeline_events(branch_id,sequence) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS timeline_observers_by_character
    ON timeline_observers(character_id,branch_id,sequence);
CREATE TABLE IF NOT EXISTS timeline_receipts(
    branch_id TEXT NOT NULL,
    operation_key TEXT NOT NULL,
    receipt_json TEXT NOT NULL,
    PRIMARY KEY(branch_id, operation_key),
    FOREIGN KEY(branch_id) REFERENCES timeline_branches(branch_id)
);
CREATE TABLE IF NOT EXISTS timeline_fact_keys(
    branch_id TEXT NOT NULL,
    sequence INTEGER NOT NULL,
    event_id TEXT NOT NULL,
    external_id TEXT,
    kind_json TEXT NOT NULL,
    PRIMARY KEY(branch_id,sequence)
);
CREATE INDEX IF NOT EXISTS timeline_keys_event ON timeline_fact_keys(branch_id,event_id,sequence);
CREATE INDEX IF NOT EXISTS timeline_keys_external ON timeline_fact_keys(branch_id,external_id,sequence);
CREATE TABLE IF NOT EXISTS timeline_acquisitions(
    branch_id TEXT NOT NULL,
    sequence INTEGER NOT NULL,
    character_id TEXT NOT NULL,
    event_id TEXT NOT NULL,
    PRIMARY KEY(branch_id,sequence,character_id,event_id)
);
CREATE INDEX IF NOT EXISTS timeline_acquisitions_by_event
    ON timeline_acquisitions(branch_id,character_id,event_id,sequence);
CREATE INDEX IF NOT EXISTS timeline_acquisitions_by_observer
    ON timeline_acquisitions(branch_id,character_id,sequence,event_id);
CREATE TABLE IF NOT EXISTS timeline_resets(
    branch_id TEXT NOT NULL,
    sequence INTEGER NOT NULL,
    character_id TEXT NOT NULL,
    PRIMARY KEY(branch_id,sequence,character_id)
);
CREATE INDEX IF NOT EXISTS timeline_resets_by_character
    ON timeline_resets(branch_id,character_id,sequence);
CREATE TABLE IF NOT EXISTS timeline_knowledge_forgets(
    branch_id TEXT NOT NULL,
    sequence INTEGER NOT NULL,
    character_id TEXT NOT NULL,
    event_id TEXT NOT NULL,
    PRIMARY KEY(branch_id,sequence,character_id,event_id)
);
CREATE INDEX IF NOT EXISTS timeline_knowledge_forgets_by_event
    ON timeline_knowledge_forgets(branch_id,character_id,event_id,sequence);
CREATE TABLE IF NOT EXISTS timeline_knowledge_epochs(
    branch_id TEXT NOT NULL,
    sequence INTEGER NOT NULL,
    character_id TEXT NOT NULL,
    PRIMARY KEY(branch_id,sequence,character_id)
);
CREATE INDEX IF NOT EXISTS timeline_knowledge_epochs_by_character
    ON timeline_knowledge_epochs(branch_id,character_id,sequence);
CREATE TABLE IF NOT EXISTS timeline_active_selection(
    slot TEXT PRIMARY KEY CHECK(slot='core'),
    branch_id TEXT NOT NULL,
    generation INTEGER NOT NULL,
    FOREIGN KEY(branch_id) REFERENCES timeline_branches(branch_id)
);
";

/// A canonical Timeline dispatch boundary. While held, SQLite's write reservation
/// prevents *any* other SQLite connection from committing a visibility change,
/// including connections that do not use our repository implementation.
/// Cancellation and unwinding release the reservation through Drop.
pub(crate) struct SqliteKnowledgeDispatchLease {
    connection: Connection,
}

impl Drop for SqliteKnowledgeDispatchLease {
    fn drop(&mut self) {
        let _ = self.connection.exec("ROLLBACK");
    }
}

fn storage(message: impl Into<String>) -> TimelineError {
    TimelineError::Storage(message.into())
}

fn parse_uuid(text: &str) -> Result<Uuid, TimelineError> {
    Uuid::parse_str(text).map_err(|_| storage("invalid persisted UUID"))
}
fn parse_u64(text: &str) -> Result<u64, TimelineError> {
    text.parse()
        .map_err(|_| storage("invalid persisted sequence"))
}
fn decode<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, TimelineError> {
    serde_json::from_str(text).map_err(|error| storage(error.to_string()))
}
fn encode<T: serde::Serialize>(value: &T) -> Result<String, TimelineError> {
    serde_json::to_string(value).map_err(|error| storage(error.to_string()))
}

/// SQLite is a replaceable transaction owner, not a second implementation of timeline rules.
/// SQLite sources are bundled through rusqlite when the sqlite-system feature is enabled.
#[derive(Clone)]
pub struct SqliteTimelineRepository {
    view: RepositoryView,
    path: PathBuf,
    commit_updates: Option<tokio::sync::watch::Sender<()>>,
    reader: Option<native::SessionReader>,
}

impl SqliteTimelineRepository {
    pub(in crate::timeline) fn enable_session_reader(&mut self) {
        self.reader.get_or_insert_with(Default::default);
    }

    pub(crate) fn attach_commit_observer(&mut self, updates: tokio::sync::watch::Sender<()>) {
        self.commit_updates = Some(updates);
    }

    /// Notify only after SQLite acknowledges the transaction. Detached readers,
    /// schema maintenance and failed transactions never publish logical changes.
    fn commit_observed(&self, connection: &Connection, changed: bool) -> Result<(), TimelineError> {
        connection.exec("COMMIT")?;
        if changed && let Some(updates) = &self.commit_updates {
            updates.send_replace(());
        }
        Ok(())
    }

    fn current_root(
        connection: &Connection,
    ) -> Result<Option<(SessionId, BranchId)>, TimelineError> {
        let selected = read_selection(connection)?;
        let rows = if let Some(selected) = selected {
            let session = branch_info(connection, selected.branch_id)?.session_id;
            connection.query(
                "SELECT session_id, branch_id FROM timeline_branches WHERE parent_id IS NULL AND session_id=?",
                &[&session.0.to_string()],
            )?
        } else {
            connection.query(
                "SELECT session_id, branch_id FROM timeline_branches WHERE parent_id IS NULL",
                &[],
            )?
        };
        match rows.as_slice() {
            [] if selected.is_none() => Ok(None),
            [row] => Ok(Some((
                SessionId(parse_uuid(&row[0])?),
                BranchId(parse_uuid(&row[1])?),
            ))),
            _ => Err(TimelineError::Conflict),
        }
    }

    pub fn open_or_create_session(&mut self) -> Result<(SessionId, BranchId), TimelineError> {
        self.require_main()?;
        let existing = self.read_snapshot(|connection| {
            let root = Self::current_root(connection)?;
            if root.is_some() {
                // Preserve startup validation of lineage, admissions and provenance without a write lock.
                load(connection)?;
            }
            Ok(root)
        })?;
        if let Some(root) = existing {
            return Ok(root);
        }
        self.with_conditional_write(|connection, store| {
            if let Some(root) = Self::current_root(connection)? {
                return Ok((root, false));
            }
            let session = SessionId::new();
            let root = BranchId::new();
            store.create_session(session, root)?;
            save_session_root(connection, store, session, root)?;
            Ok(((session, root), true))
        })
    }

    pub fn open(path: impl AsRef<Path>) -> Result<Self, TimelineError> {
        let path = path.as_ref();
        if path.to_string_lossy() == ":memory:" {
            return Err(storage("SQLite timeline requires a file path"));
        }
        let repo = Self {
            path: path.to_path_buf(),
            commit_updates: None,
            view: RepositoryView::Main,
            reader: None,
        };
        let conn = repo.connection()?;
        conn.exec("PRAGMA journal_mode = WAL")?;
        conn.exec("BEGIN IMMEDIATE")?;
        let result = (|| {
            let actor_columns =
                conn.query("SELECT name FROM pragma_table_info('timeline_actors')", &[])?;
            let had_actors = !actor_columns.is_empty();
            if had_actors && !actor_columns.iter().any(|row| row[0] == "role") {
                return Err(storage("timeline_actors has no explicit actor roles"));
            }
            conn.exec(SCHEMA)?;
            conn.exec(unity_sessions::SCHEMA)?;
            conn.exec(views::SCHEMA)?;
            unity_sessions::instances::initialize(&conn)?;
            let versions = conn.query("SELECT version FROM timeline_schema", &[])?;
            match versions.as_slice() {
                [] => conn.write(
                    "INSERT INTO timeline_schema(version) VALUES(?)",
                    &[SCHEMA_VERSION],
                ),
                [version] if version[0] == SCHEMA_VERSION && had_actors => Ok(()),
                [version] if version[0] == SCHEMA_VERSION => Err(storage(
                    "timeline_actors is missing from an actor-aware database",
                )),
                [version] if version[0] == "3" && had_actors => {
                    migrate_twod_primary_actors(&conn)?;
                    conn.write("UPDATE timeline_schema SET version=?", &[SCHEMA_VERSION])
                }
                [version] if matches!(version[0].as_str(), "1" | "2") => {
                    if version[0] == "1" {
                        for row in conn.query(
                            "SELECT fact_json FROM timeline_events ORDER BY branch_id,sequence",
                            &[],
                        )? {
                            index_fact(&conn, &decode::<TimelineFact>(&row[0])?)?;
                        }
                    }
                    if !had_actors {
                        migrate_template_sessions_to_actors(&conn)?;
                    } else {
                        migrate_twod_primary_actors(&conn)?;
                    }
                    conn.write("UPDATE timeline_schema SET version=?", &[SCHEMA_VERSION])
                }
                _ => Err(storage("unsupported timeline schema version")),
            }
        })();
        if result.is_ok() {
            conn.exec("COMMIT")?;
        } else {
            conn.exec("ROLLBACK")?;
        }
        result?;
        Ok(repo)
    }

    /// Explicitly reconstructs all read-only lookup tables from canonical Timeline facts.
    /// Failure rolls back the whole rebuild, never replacing or rewriting the events,
    /// receipts, branch selection or the logical Timeline revision.
    pub fn rebuild_derived_indexes(&mut self) -> Result<(), TimelineError> {
        let connection = self.connection()?;
        connection.exec("BEGIN IMMEDIATE")?;
        let result = maintenance::rebuild_in_transaction(&connection);
        match result {
            Ok(()) => connection.exec("COMMIT"),
            Err(error) => {
                connection.exec("ROLLBACK")?;
                Err(error)
            }
        }
    }

    pub(crate) fn archive_snapshot(&self) -> Result<TimelineStore, TimelineError> {
        self.read_snapshot(load)
    }

    /// Hold a writer reservation throughout offline asset maintenance. No schema
    /// creation or migration is permitted and the transaction is always rolled back.
    pub(crate) fn with_asset_maintenance_snapshot<T>(
        path: &Path,
        operation: impl FnOnce(&TimelineStore, u64) -> Result<T, super::archive::SessionArchiveError>,
    ) -> Result<T, super::archive::SessionArchiveError> {
        let connection = Connection::open_existing(path)?;
        connection.exec("BEGIN IMMEDIATE")?;
        let result = (|| {
            let store = checked_asset_snapshot(&connection)?;
            operation(&store, revision(&connection)?)
        })();
        connection.exec("ROLLBACK")?;
        result
    }

    pub(crate) fn read_asset_maintenance_snapshot(
        path: &Path,
    ) -> Result<TimelineStore, TimelineError> {
        let connection = Connection::open_read_only(path)?;
        connection.exec("BEGIN")?;
        let result = checked_asset_snapshot(&connection);
        connection.exec("ROLLBACK")?;
        result
    }

    /// Publish every new branch in the same SQLite transaction; a failed
    /// validation or storage write leaves no partially restored session.
    pub(crate) fn archive_install_with_provenance(
        &mut self,
        branches: Vec<Branch>,
        provenance: Option<SessionProvenance>,
        owners: Vec<CharacterOwner>,
    ) -> Result<(), TimelineError> {
        self.archive_install(branches, provenance, owners, false)
    }

    pub(crate) fn archive_install(
        &mut self,
        branches: Vec<Branch>,
        provenance: Option<SessionProvenance>,
        owners: Vec<CharacterOwner>,
        select_if_empty: bool,
    ) -> Result<(), TimelineError> {
        let session = branches.first().map(|branch| branch.info.session_id);
        let root = branches
            .iter()
            .find(|branch| branch.info.parent.is_none())
            .map(|branch| branch.info.id);
        let ids = branches
            .iter()
            .map(|branch| branch.info.id)
            .collect::<Vec<_>>();
        self.with_write(move |connection, store| {
            store.install_archive_branches_with_provenance(branches, provenance, owners)?;
            for id in ids {
                save_branch(connection, store, id)?;
            }
            if let Some(session) = session {
                for owner in store.owners(session) {
                    insert_actor(connection, *owner)?;
                }
            }
            if let Some(session) = session
                && let Some(provenance) = store.session_provenance(session)
            {
                connection.write(
                    "INSERT INTO timeline_session_provenance(session_id,metadata_json) VALUES(?,?)",
                    &[&session.0.to_string(), &encode(provenance)?],
                )?;
            }
            if select_if_empty && read_selection(connection)?.is_none() {
                let root = root.ok_or(TimelineError::Invalid("archive has no root branch"))?;
                select_branch_in_transaction(connection, root, None)?;
            }
            Ok(())
        })
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn fork_and_select_checkpoint(
        &mut self,
        parent: BranchId,
        expected_parent_head: u64,
        checkpoint: EventId,
        child: BranchId,
        expected: TimelineSelection,
    ) -> Result<TimelineSelection, TimelineError> {
        self.fork_and_select_anchor(
            parent,
            expected_parent_head,
            ForkAnchor::Checkpoint(checkpoint),
            child,
            expected,
        )
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn fork_and_select_player_input(
        &mut self,
        parent: BranchId,
        expected_parent_head: u64,
        input: EventId,
        character: CharacterId,
        child: BranchId,
        expected: TimelineSelection,
    ) -> Result<TimelineSelection, TimelineError> {
        self.fork_and_select_anchor(
            parent,
            expected_parent_head,
            ForkAnchor::PlayerInput(input, character),
            child,
            expected,
        )
    }

    pub(crate) fn fork_and_select_regenerate_input(
        &mut self,
        receipt: &RegenerateAdmissionReceipt,
    ) -> Result<TimelineSelection, TimelineError> {
        self.fork_and_select_anchor(
            receipt.parent_branch,
            receipt.parent_head,
            ForkAnchor::Regenerate(receipt),
            receipt.child_branch,
            TimelineSelection {
                branch_id: receipt.parent_branch,
                generation: receipt.parent_generation,
            },
        )
    }

    /// Fork, active selection and timeline revision commit in one SQLite
    /// BEGIN IMMEDIATE transaction; even an injected selection failure rolls
    /// back the new branch and its inherited prefix.
    fn fork_and_select_anchor(
        &mut self,
        parent: BranchId,
        expected_parent_head: u64,
        anchor: ForkAnchor<'_>,
        child: BranchId,
        expected: TimelineSelection,
    ) -> Result<TimelineSelection, TimelineError> {
        self.with_write(|connection, store| {
            if expected.branch_id != parent || read_selection(connection)? != Some(expected) {
                return Err(TimelineError::ConcurrentWrite);
            }
            views::guard_branch_change(connection, parent)?;
            if store.branch(parent)?.head_sequence != expected_parent_head {
                return Err(TimelineError::ConcurrentWrite);
            }
            if store.branch(child).is_ok() {
                return Err(TimelineError::Conflict);
            }
            match anchor {
                ForkAnchor::Regenerate(receipt) => store.fork_at_regenerate_input(
                    parent,
                    receipt.original_input,
                    receipt.character,
                    child,
                    receipt,
                )?,
                ForkAnchor::PlayerInput(anchor, character) => {
                    store.fork_at_player_input(parent, anchor, character, child)?
                }
                ForkAnchor::Checkpoint(anchor) => store.fork(parent, anchor, child)?,
            };
            save_branch(connection, store, child)?;
            select_branch_in_transaction(connection, child, Some(expected))
        })
    }

    /// Validate the exact pinned view under the SAME SQLite reservation that
    /// stays active until the provider operation has completed or been dropped.
    /// A plain SELECT/re-read before an external await is not sufficient in WAL.
    pub(crate) fn admit_knowledge_dispatch(
        &self,
        turn: TimelineTurn,
        sources: &[KnowledgeDispatchSource],
    ) -> Result<SqliteKnowledgeDispatchLease, TimelineError> {
        let connection = Connection::open_existing(&self.path)?;
        connection.exec("BEGIN IMMEDIATE")?;
        let validation = (|| {
            if self.write_selection(&connection, WriteScope::Gameplay)? != Some(turn.selection) {
                return Err(TimelineError::ConcurrentWrite);
            }
            let store = load(&connection)?;
            if store.branch(turn.selection.branch_id)?.head_sequence < turn.context_head {
                return Err(TimelineError::ConcurrentWrite);
            }
            SessionWorkspace::from_selection(turn.selection).assert_current(&store, turn)?;
            if !sources.is_empty() {
                let needs_memories = sources
                    .iter()
                    .any(|source| matches!(source, KnowledgeDispatchSource::Memory(..)));
                let needs_history = sources
                    .iter()
                    .any(|source| matches!(source, KnowledgeDispatchSource::History(..)));
                let memories = if needs_memories {
                    crate::timeline::character_projection::character_memories_at(
                        &store.world(turn.selection.branch_id)?,
                        turn.character,
                    )?
                    .all()
                } else {
                    Vec::new()
                };
                let history = if needs_history {
                    let world = store.world(turn.selection.branch_id)?;
                    let head = store.branch(turn.selection.branch_id)?.head_sequence;
                    crate::timeline::view::MitaView::from_facts(
                        turn.selection.branch_id,
                        head,
                        turn.character,
                        &world,
                    )
                    .messages()
                } else {
                    Vec::new()
                };
                for source in sources {
                    let admitted = match source {
                        KnowledgeDispatchSource::Memory(id, content) => {
                            memories.iter().any(|record| {
                                record.id == *id
                                    && record.content == *content
                                    && record.state == crate::memory::MemoryState::Active
                                    && matches!(
                                        record.kind,
                                        crate::memory::MemoryKind::Fact
                                            | crate::memory::MemoryKind::RagOnly
                                    )
                            })
                        }
                        KnowledgeDispatchSource::History(id, content) => {
                            history.iter().any(|message| {
                                message.event_id == *id
                                    && !content.is_empty()
                                    && message.content.starts_with(content)
                            })
                        }
                    };
                    if !admitted {
                        return Err(TimelineError::ConcurrentWrite);
                    }
                }
            }
            Ok(())
        })();
        match validation {
            Ok(()) => Ok(SqliteKnowledgeDispatchLease { connection }),
            Err(error) => {
                let _ = connection.exec("ROLLBACK");
                Err(error)
            }
        }
    }

    fn connection(&self) -> Result<Connection, TimelineError> {
        match self.view {
            RepositoryView::Main => Connection::open(&self.path),
            _ => Connection::open_read_only(&self.path),
        }
    }

    fn read_snapshot<T>(
        &self,
        operation: impl FnOnce(&Connection) -> Result<T, TimelineError>,
    ) -> Result<T, TimelineError> {
        // Reuse a handle, never a transaction. Parallel and nested reads own independent snapshots.
        let connection = match &self.reader {
            Some(reader) => reader.checkout(&self.path)?,
            None => self.connection()?,
        };
        connection.exec("BEGIN")?;
        let result = operation(&connection);
        connection.exec("ROLLBACK")?;
        if result.is_ok()
            && let Some(reader) = &self.reader
        {
            reader.release(connection)?;
        }
        result
    }

    pub(in crate::timeline) fn current_primary_turn(
        &self,
        session: SessionId,
        selection: TimelineSelection,
        character: CharacterId,
    ) -> Result<TimelineTurn, TimelineError> {
        self.read_snapshot(|connection| {
            if self.view_selection(connection)? != Some(selection) {
                return Err(TimelineError::ConcurrentWrite);
            }
            let branch = selection.branch_id;
            let info = branch_info(connection, branch)?;
            if info.session_id != session {
                return Err(TimelineError::Conflict);
            }
            let owner = read_primary_actor(connection, session, character)?
                .ok_or_else(|| storage("session has no primary actor for the turn"))?;
            Ok(TimelineTurn {
                selection,
                context_head: info.head_sequence,
                character,
                owner: owner.key(),
                context_epoch: IndexedWorld::new(connection, branch)?.latest_reset(character)?,
                trigger: None,
            })
        })
    }

    pub(in crate::timeline) fn read_projection_prefix(
        &self,
        session: SessionId,
        at: ContextAnchor,
        previous: Option<CommittedPrefix>,
    ) -> Result<ProjectionPrefixRead, TimelineError> {
        self.read_snapshot(|connection| {
            let branch = BranchId(at.branch_id);
            let info = branch_info(connection, branch)?;
            if info.session_id != session || at.through > info.head_sequence {
                return Err(TimelineError::Invalid(
                    "projection prefix is outside the session",
                ));
            }
            prefix::read_projection_prefix(session, at, previous, |after, through, limit| {
                read_page(connection, branch, after, Some(through), limit, None)
            })
        })
    }

    fn read_context_projected<T>(
        &self,
        character: CharacterId,
        at: ContextAnchor,
        require_current_epoch: bool,
        project: impl FnOnce(
            &IndexedWorld<'_>,
            ContextReadVersion,
            SessionId,
        ) -> Result<T, TimelineError>,
    ) -> Result<Option<T>, TimelineError> {
        self.read_snapshot(|connection| {
            let branch = BranchId(at.branch_id);
            let selection = self
                .view_selection(connection)?
                .ok_or(TimelineError::NotFound)?;
            if require_current_epoch && selection.branch_id != branch {
                return Err(TimelineError::ConcurrentWrite);
            }
            let info = branch_info(connection, branch)?;
            let head = info.head_sequence;
            let world = IndexedWorld::through(connection, branch, Some(at.through))?;
            let epoch = world.latest_reset(character)?;
            if require_current_epoch
                && at.through != head
                && epoch
                    != IndexedWorld::through(connection, branch, Some(head))?
                        .latest_reset(character)?
            {
                return Ok(None);
            }
            let version = ContextReadVersion::new(
                at,
                character,
                head,
                epoch,
                selection,
                Some(revision(connection)?),
            );
            Ok(Some(project(&world, version, info.session_id)?))
        })
    }

    pub(in crate::timeline) fn read_context(
        &self,
        character: CharacterId,
        at: ContextAnchor,
        require_current_epoch: bool,
        cache: &mut ContextSummaryCache,
    ) -> Result<Option<IndexedContext>, TimelineError> {
        self.read_context_projected(character, at, require_current_epoch, |world, version, _| {
            let summary = cache.get_or_project(version, || {
                ContextSummary::from_effects(
                    character,
                    at,
                    &world.context_facts(character)?,
                    world.count_replies(character)?,
                )
            })?;
            Ok((version, summary, world.view(character)?))
        })
    }

    pub(in crate::timeline) fn read_conversation_context(
        &self,
        character: CharacterId,
        at: ContextAnchor,
        cache: &mut ContextSummaryCache,
    ) -> Result<crate::timeline::CharacterConversationView, TimelineError> {
        self.read_context_projected(character, at, false, |world, version, session| {
            let branch = BranchId(at.branch_id);
            let read = |after, through, limit| {
                read_page(world.connection, branch, after, Some(through), limit, None)
            };
            let prefix = CommittedPrefix::read(session, at, read)?;
            cache.conversation_view(
                version,
                prefix,
                |prior| prior.certifies_extension(session, at, read),
                |after| world.view_after(character, after),
                |after| {
                    Ok((
                        world.state_facts_after(character, after)?,
                        world.count_replies_after(character, after)?,
                    ))
                },
            )
        })?
        .ok_or(TimelineError::ConcurrentWrite)
    }

    pub(crate) fn observe_changes(
        &self,
        previous: Option<(TimelineSelection, u64)>,
    ) -> Result<Option<PersistentTimelineObservation>, TimelineError> {
        self.read_snapshot(|connection| {
            let selection = self
                .view_selection(connection)?
                .ok_or(TimelineError::NotFound)?;
            let revision = revision(connection)?;
            if previous == Some((selection, revision)) {
                return Ok(None);
            }
            let world = IndexedWorld::through(connection, selection.branch_id, None)?;
            let epochs = CharacterId::ALL
                .into_iter()
                .map(|character| {
                    world
                        .latest_reset(character)
                        .map(|epoch| (character, epoch))
                })
                .collect::<Result<_, _>>()?;
            Ok(Some(PersistentTimelineObservation {
                selection,
                revision,
                epochs,
            }))
        })
    }

    fn with_write<T>(
        &mut self,
        apply: impl FnOnce(&Connection, &mut TimelineStore) -> Result<T, TimelineError>,
    ) -> Result<T, TimelineError> {
        self.with_conditional_write(|connection, store| {
            apply(connection, store).map(|value| (value, true))
        })
    }

    fn with_conditional_write<T>(
        &mut self,
        apply: impl FnOnce(&Connection, &mut TimelineStore) -> Result<(T, bool), TimelineError>,
    ) -> Result<T, TimelineError> {
        self.require_main()?;
        let connection = self.connection()?;
        connection.exec("BEGIN IMMEDIATE")?;
        let result = (|| {
            let mut store = load(&connection)?;
            let (value, changed) = apply(&connection, &mut store)?;
            if changed {
                advance_revision(&connection, revision(&connection)?)?;
            }
            Ok((value, changed))
        })();
        match result {
            Ok((value, changed)) => {
                self.commit_observed(&connection, changed)?;
                Ok(value)
            }
            Err(error) => {
                connection.exec("ROLLBACK")?;
                Err(error)
            }
        }
    }
}

fn actor_role_text(role: ActorRole) -> &'static str {
    match role {
        ActorRole::Primary => "primary",
        ActorRole::Instance => "instance",
    }
}

fn parse_actor_role(text: &str) -> Result<ActorRole, TimelineError> {
    match text {
        "primary" => Ok(ActorRole::Primary),
        "instance" => Ok(ActorRole::Instance),
        _ => Err(storage("unknown persisted actor role")),
    }
}

fn actor_from_row(session: SessionId, row: &[String]) -> Result<CharacterOwner, TimelineError> {
    let key = ActorKey::new(session, ActorId(parse_uuid(&row[0])?));
    let template =
        CharacterId::parse(&row[1]).ok_or_else(|| storage("unknown persisted actor template"))?;
    Ok(match parse_actor_role(&row[2])? {
        ActorRole::Primary => CharacterOwner::primary(key, template),
        ActorRole::Instance => CharacterOwner::instance(key, template),
    })
}

fn read_actors(
    connection: &Connection,
    session: SessionId,
) -> Result<Vec<CharacterOwner>, TimelineError> {
    let rows = connection.query(
        "SELECT actor_id, template, role FROM timeline_actors WHERE session_id=? ORDER BY ordinal",
        &[&session.0.to_string()],
    )?;
    rows.iter()
        .map(|row| actor_from_row(session, row))
        .collect()
}

fn read_actor(
    connection: &Connection,
    actor: ActorId,
) -> Result<Option<CharacterOwner>, TimelineError> {
    let rows = connection.query(
        "SELECT actor_id, template, role, session_id FROM timeline_actors WHERE actor_id=?",
        &[&actor.0.to_string()],
    )?;
    match rows.as_slice() {
        [] => Ok(None),
        [row] => {
            let session = SessionId(parse_uuid(&row[3])?);
            Ok(Some(actor_from_row(session, row)?))
        }
        _ => Err(TimelineError::Conflict),
    }
}

fn read_primary_actor(
    connection: &Connection,
    session: SessionId,
    template: CharacterId,
) -> Result<Option<CharacterOwner>, TimelineError> {
    let rows = connection.query(
        "SELECT actor_id, template, role FROM timeline_actors
         WHERE session_id=? AND template=? AND role='primary'",
        &[&session.0.to_string(), template.as_str()],
    )?;
    match rows.as_slice() {
        [] => Ok(None),
        [row] => Ok(Some(actor_from_row(session, row)?)),
        _ => Err(TimelineError::Conflict),
    }
}

/// Writes one immutable binding. The partial unique index keeps a session at one
/// primary instance per template, and the check below reports that as a conflict
/// instead of a storage failure.
fn insert_actor(connection: &Connection, owner: CharacterOwner) -> Result<(), TimelineError> {
    if let Some(stored) = read_actor(connection, owner.actor())? {
        return if stored == owner {
            Ok(())
        } else {
            Err(TimelineError::Conflict)
        };
    }
    if owner.is_primary()
        && read_primary_actor(connection, owner.session(), owner.template())?.is_some()
    {
        return Err(TimelineError::Conflict);
    }
    connection.write(
        "INSERT INTO timeline_actors(actor_id, session_id, template, role) VALUES(?,?,?,?)",
        &[
            &owner.actor().0.to_string(),
            &owner.session().0.to_string(),
            owner.template().as_str(),
            actor_role_text(owner.role()),
        ],
    )?;
    Ok(())
}

fn save_session_root(
    connection: &Connection,
    store: &TimelineStore,
    session: SessionId,
    root: BranchId,
) -> Result<(), TimelineError> {
    save_branch(connection, store, root)?;
    for owner in store.owners(session) {
        insert_actor(connection, *owner)?;
    }
    Ok(())
}

fn migrate_template_sessions_to_actors(connection: &Connection) -> Result<(), TimelineError> {
    for row in connection.query(
        "SELECT session_id FROM timeline_branches WHERE parent_id IS NULL ORDER BY session_id",
        &[],
    )? {
        let session = SessionId(parse_uuid(&row[0])?);
        for template in CharacterId::ALL {
            let key = ActorKey::new(session, ActorId::new());
            insert_actor(connection, CharacterOwner::primary(key, template))?;
        }
    }
    Ok(())
}

fn migrate_twod_primary_actors(connection: &Connection) -> Result<(), TimelineError> {
    for row in connection.query(
        "SELECT b.session_id FROM timeline_branches b WHERE b.parent_id IS NULL
         AND NOT EXISTS (SELECT 1 FROM timeline_actors a
             WHERE a.session_id=b.session_id AND a.template=? AND a.role='primary')",
        &[CharacterId::TwoD.as_str()],
    )? {
        let session = SessionId(parse_uuid(&row[0])?);
        let key = ActorKey::new(session, ActorId::new());
        insert_actor(connection, CharacterOwner::primary(key, CharacterId::TwoD))?;
    }
    Ok(())
}

fn revision(connection: &Connection) -> Result<u64, TimelineError> {
    let rows = connection.query("SELECT revision FROM timeline_revision WHERE slot=1", &[])?;
    let [row] = rows.as_slice() else {
        return Err(storage("timeline revision metadata missing"));
    };
    parse_u64(&row[0])
}

fn advance_revision(connection: &Connection, current: u64) -> Result<u64, TimelineError> {
    let next = current
        .checked_add(1)
        .filter(|next| *next <= i64::MAX as u64)
        .ok_or(TimelineError::Invalid("timeline revision overflow"))?;
    connection.write(
        "UPDATE timeline_revision SET revision=? WHERE slot=1 AND revision=?",
        &[&next.to_string(), &current.to_string()],
    )?;
    if revision(connection)? != next {
        return Err(TimelineError::ConcurrentWrite);
    }
    Ok(next)
}

fn branch_info(connection: &Connection, branch: BranchId) -> Result<BranchInfo, TimelineError> {
    let rows = connection.query(
        "SELECT session_id,ifnull(parent_id,''),fork_sequence,head_sequence,ifnull(checkpoint_id,'') FROM timeline_branches WHERE branch_id=?",
        &[&branch.0.to_string()],
    )?;
    let [row] = rows.as_slice() else {
        return Err(TimelineError::NotFound);
    };
    Ok(BranchInfo {
        id: branch,
        session_id: SessionId(parse_uuid(&row[0])?),
        parent: if row[1].is_empty() {
            None
        } else {
            Some(BranchId(parse_uuid(&row[1])?))
        },
        fork_sequence: parse_u64(&row[2])?,
        head_sequence: parse_u64(&row[3])?,
        checkpoint: if row[4].is_empty() {
            None
        } else {
            Some(EventId(parse_uuid(&row[4])?))
        },
    })
}

fn checked_asset_snapshot(connection: &Connection) -> Result<TimelineStore, TimelineError> {
    if connection.query("SELECT version FROM timeline_schema", &[])?
        != [vec![SCHEMA_VERSION.to_owned()]]
    {
        return Err(storage("unsupported timeline schema version"));
    }
    backup::verify_sqlite_integrity(connection)?;
    load(connection)
}

fn load(connection: &Connection) -> Result<TimelineStore, TimelineError> {
    let mut branches = Vec::new();
    for row in connection.query("SELECT branch_id, session_id, ifnull(parent_id,''), fork_sequence, head_sequence, ifnull(checkpoint_id,'') FROM timeline_branches ORDER BY branch_id", &[])? {
        let id = BranchId(parse_uuid(&row[0])?);
        let info = BranchInfo {
            id,
            session_id: SessionId(parse_uuid(&row[1])?),
            parent: if row[2].is_empty() { None } else { Some(BranchId(parse_uuid(&row[2])?)) },
            fork_sequence: parse_u64(&row[3])?,
            head_sequence: parse_u64(&row[4])?,
            checkpoint: if row[5].is_empty() { None } else { Some(EventId(parse_uuid(&row[5])?)) },
        };
        let mut events = Vec::new();
        for event in connection.query("SELECT fact_json FROM timeline_events WHERE branch_id=? ORDER BY sequence", &[&row[0]])? {
            events.push(decode(&event[0])?);
        }
        let mut receipts = std::collections::HashMap::new();
        for receipt in connection.query("SELECT operation_key, receipt_json FROM timeline_receipts WHERE branch_id=?", &[&row[0]])? {
            receipts.insert(receipt[0].clone(), decode::<Receipt>(&receipt[1])?);
        }
        branches.push(Branch { info, events, receipts });
    }
    let mut provenance = Vec::new();
    for row in connection.query(
        "SELECT session_id,metadata_json FROM timeline_session_provenance",
        &[],
    )? {
        provenance.push((
            SessionId(parse_uuid(&row[0])?),
            decode::<SessionProvenance>(&row[1])?,
        ));
    }
    let mut store = TimelineStore::load_persisted_with_provenance(branches, provenance)?;
    for row in connection.query(
        "SELECT actor_id, session_id, template, role FROM timeline_actors ORDER BY ordinal",
        &[],
    )? {
        let session = SessionId(parse_uuid(&row[1])?);
        let actor = actor_from_row(session, &[row[0].clone(), row[2].clone(), row[3].clone()])?;
        store.bind_owner(actor)?;
    }
    Ok(store)
}

/// Materialized *facts*, not domain decisions. These indexes are derived from
/// immutable events and may be rebuilt from them during schema migration.
fn index_fact(conn: &Connection, fact: &TimelineFact) -> Result<(), TimelineError> {
    let branch = fact.branch_id.0.to_string();
    let sequence = fact.sequence.to_string();
    conn.write(
        "INSERT INTO timeline_fact_keys(branch_id,sequence,event_id,external_id,kind_json) VALUES(?,?,?,nullif(?,''),?)",
        &[&branch, &sequence, &fact.draft.id.0.to_string(),
          fact.draft.external_message_id.as_deref().unwrap_or(""), &encode(&fact.draft.kind)?],
    )?;
    for observer in &fact.draft.observers {
        let character = observer.to_string();
        let Some(change) = crate::timeline::domain::knowledge_change(fact, *observer) else {
            continue;
        };
        if change.reset {
            conn.write(
                "INSERT INTO timeline_resets(branch_id,sequence,character_id) VALUES(?,?,?)",
                &[&branch, &sequence, &character],
            )?;
        }
        if !change.forgotten.is_empty() || !change.revealed.is_empty() {
            conn.write(
                "INSERT INTO timeline_knowledge_epochs(branch_id,sequence,character_id) VALUES(?,?,?)",
                &[&branch, &sequence, &character],
            )?;
        }
        for forgotten in change.forgotten {
            conn.write(
                "INSERT INTO timeline_knowledge_forgets(branch_id,sequence,character_id,event_id) VALUES(?,?,?,?)",
                &[&branch, &sequence, &character, &forgotten.0.to_string()],
            )?;
        }
        for acquired in std::iter::once(change.acquired).chain(change.revealed) {
            conn.write(
                "INSERT INTO timeline_acquisitions(branch_id,sequence,character_id,event_id) VALUES(?,?,?,?)",
                &[&branch, &sequence, &character, &acquired.0.to_string()],
            )?;
        }
    }
    Ok(())
}

/// A bounded branch lineage with each ancestor cutoff; siblings never leak
/// into this read-only lookup. The transaction holds a stable branch world.
struct IndexedWorld<'a> {
    connection: &'a Connection,
    lineage: Vec<(BranchId, u64)>,
}

impl<'a> IndexedWorld<'a> {
    fn new(connection: &'a Connection, branch: BranchId) -> Result<Self, TimelineError> {
        Self::through(connection, branch, None)
    }

    fn through(
        connection: &'a Connection,
        branch: BranchId,
        through: Option<u64>,
    ) -> Result<Self, TimelineError> {
        let mut lineage = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut next = Some(branch);
        let mut ceiling = through;
        while let Some(id) = next {
            if !seen.insert(id) {
                return Err(storage("cyclic branch lineage"));
            }
            let info = branch_info(connection, id)?;
            if ceiling.is_some_and(|value| value > info.head_sequence) {
                return Err(TimelineError::Invalid("read position exceeds branch head"));
            }
            let cutoff = ceiling.unwrap_or(info.head_sequence);
            lineage.push((id, cutoff));
            ceiling = Some(info.fork_sequence.min(cutoff));
            next = info.parent;
        }
        Ok(Self {
            connection,
            lineage,
        })
    }
    fn fact(&self, event: EventId) -> Result<TimelineFact, TimelineError> {
        for (branch, cutoff) in &self.lineage {
            let rows = self.connection.query(
                "SELECT e.fact_json FROM timeline_fact_keys k JOIN timeline_events e ON e.branch_id=k.branch_id AND e.sequence=k.sequence WHERE k.branch_id=? AND k.event_id=? AND k.sequence<=? ORDER BY k.sequence DESC LIMIT 1",
                &[&branch.0.to_string(), &event.0.to_string(), &cutoff.to_string()],
            )?;
            if let Some(row) = rows.first() {
                return decode(&row[0]);
            }
        }
        Err(TimelineError::NotFound)
    }

    fn view(&self, character: CharacterId) -> Result<Vec<KnownEvent>, TimelineError> {
        self.view_after(character, 0)
    }

    fn view_after(
        &self,
        character: CharacterId,
        after: u64,
    ) -> Result<Vec<KnownEvent>, TimelineError> {
        let reset = self
            .max_position("timeline_resets", character, None)?
            .unwrap_or(0);
        let lineage =
            serde_json::to_string(&self.lineage).map_err(|error| storage(error.to_string()))?;
        // Drive fact lookups from observer acquisitions, not from the branch prefix.
        self.connection
            .query(
                "WITH lineage AS (
                SELECT json_extract(value, '$[0]') AS branch_id,
                       json_extract(value, '$[1]') AS cutoff
                FROM json_each(?1)
             ), acquired AS (
                SELECT a.event_id, max(a.sequence) AS learned_at
                FROM lineage l
                JOIN timeline_acquisitions a
                  ON a.branch_id=l.branch_id AND a.sequence<=l.cutoff
                WHERE a.character_id=?2 AND a.sequence>=?3 AND a.sequence>?4
                GROUP BY a.event_id
             )
             SELECT e.fact_json, a.learned_at
             FROM acquired a
             CROSS JOIN lineage l
             JOIN timeline_fact_keys k
               ON k.branch_id=l.branch_id AND k.event_id=a.event_id AND k.sequence<=l.cutoff
             JOIN timeline_events e ON e.branch_id=k.branch_id AND e.sequence=k.sequence
             WHERE NOT EXISTS (
                SELECT 1 FROM lineage f
                JOIN timeline_knowledge_forgets kf
                  ON kf.branch_id=f.branch_id AND kf.sequence<=f.cutoff
                WHERE kf.character_id=?2 AND kf.event_id=a.event_id
                  AND kf.sequence>=a.learned_at
             )
             ORDER BY a.learned_at,k.sequence",
                &[
                    &lineage,
                    &character.to_string(),
                    &reset.to_string(),
                    &after.to_string(),
                ],
            )?
            .into_iter()
            .map(|row| {
                Ok(KnownEvent {
                    fact: decode(&row[0])?,
                    learned_at: parse_u64(&row[1])?,
                })
            })
            .collect()
    }

    fn context_facts(&self, character: CharacterId) -> Result<Vec<TimelineFact>, TimelineError> {
        let mut facts = Vec::new();
        for (branch, cutoff) in &self.lineage {
            let rows = self.connection.query(
                "SELECT fact_json FROM timeline_events
                 WHERE branch_id=?1 AND sequence<=?2
                   AND json_extract(fact_json,'$.draft.actor')=?3
                   AND json_extract(fact_json,'$.draft.actor') IS NOT NULL
                   AND json_extract(fact_json,'$.draft.kind') IN (
                     'CharacterStateChanged', 'CharacterWorkingStateReplaced',
                     'CharacterMemoryChanged', 'CharacterVariablesChanged',
                     'GameStateCaptured')
                 UNION ALL
                 SELECT fact_json FROM timeline_events INDEXED BY timeline_retrieved_facts
                 WHERE branch_id=?1 AND sequence<=?2
                   AND json_extract(fact_json,'$.draft.actor')=?3
                   AND json_extract(fact_json,'$.draft.kind')='CharacterMessage'
                   AND json_type(fact_json,'$.draft.payload.retrieved_facts')='array'",
                &[
                    &branch.0.to_string(),
                    &cutoff.to_string(),
                    character.as_str(),
                ],
            )?;
            for row in rows {
                facts.push(decode::<TimelineFact>(&row[0])?);
            }
        }
        if let Some(reset) = self.max_position("timeline_resets", character, None)? {
            let (branch, _) = self.lineage[0];
            facts.extend(read_page(
                self.connection,
                branch,
                reset - 1,
                Some(reset),
                1,
                None,
            )?);
        }
        facts.sort_unstable_by_key(|fact| fact.sequence);
        Ok(facts)
    }

    fn state_facts_after(
        &self,
        character: CharacterId,
        after: u64,
    ) -> Result<Vec<TimelineFact>, TimelineError> {
        let mut facts = Vec::new();
        for (branch, cutoff) in &self.lineage {
            if *cutoff <= after {
                continue;
            }
            for row in self.connection.query(
                "SELECT fact_json FROM timeline_events
                 WHERE branch_id=?1 AND sequence<=?2 AND sequence>?4
                   AND (
                     (json_extract(fact_json,'$.draft.actor')=?3
                      AND json_extract(fact_json,'$.draft.kind')='CharacterStateChanged')
                     OR (json_extract(fact_json,'$.draft.kind')='CharacterContextReset'
                      AND json_extract(fact_json,'$.draft.payload.hardcore_death_id') IS NOT NULL
                      AND EXISTS(SELECT 1 FROM json_each(fact_json,'$.draft.observers') WHERE value=?3))
                   )",
                &[&branch.0.to_string(), &cutoff.to_string(), character.as_str(), &after.to_string()],
            )? {
                facts.push(decode::<TimelineFact>(&row[0])?);
            }
        }
        facts.sort_unstable_by_key(|fact| fact.sequence);
        Ok(facts)
    }

    fn needs_regenerate_history(&self, drafts: &[EventDraft]) -> Result<bool, TimelineError> {
        let mut requests = std::collections::HashSet::new();
        for draft in drafts {
            match draft.kind {
                EventKind::RegenerateAdmitted
                | EventKind::RegenerateAbandoned
                | EventKind::RegenerateMayHaveDispatched => return Ok(true),
                EventKind::CharacterMessage => {
                    if let Some(request) = draft
                        .payload
                        .get("request_id")
                        .and_then(Value::as_str)
                        .and_then(|value| Uuid::parse_str(value).ok())
                    {
                        requests.insert(request);
                    }
                }
                _ => {}
            }
        }
        if requests.is_empty() {
            return Ok(false);
        }
        // Only a prior admission can subject an ordinary reply to a regenerate contract.
        // Compare parsed UUIDs as in the domain validator, including non-canonical spellings.
        for (branch, cutoff) in &self.lineage {
            let matches = self.connection.count_matching_text(
                "SELECT json_extract(fact_json,'$.draft.payload.regenerate_admission.request')
                 FROM timeline_events INDEXED BY timeline_regenerate_markers_by_request
                 WHERE branch_id=?1 AND sequence<=?2
                   AND json_extract(fact_json,'$.draft.kind')='BranchCreated'
                   AND json_extract(fact_json,'$.draft.payload.regenerate_admission.request') IS NOT NULL
                 UNION ALL
                 SELECT json_extract(fact_json,'$.draft.payload.same_branch_regenerate_admission.request')
                 FROM timeline_events INDEXED BY timeline_same_branch_regenerate_by_request
                 WHERE branch_id=?1 AND sequence<=?2
                   AND json_extract(fact_json,'$.draft.kind')='RegenerateAdmitted'
                   AND json_extract(fact_json,'$.draft.payload.same_branch_regenerate_admission.request') IS NOT NULL",
                &[&branch.0.to_string(), &cutoff.to_string()],
                |id| Uuid::parse_str(id).is_ok_and(|id| requests.contains(&id)),
            )?;
            if matches != 0 {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn count_replies(&self, character: CharacterId) -> Result<u64, TimelineError> {
        self.count_replies_after(character, 0)
    }

    fn count_replies_after(
        &self,
        character: CharacterId,
        after: u64,
    ) -> Result<u64, TimelineError> {
        let mut count = 0_u64;
        for (branch, cutoff) in &self.lineage {
            if *cutoff <= after {
                continue;
            }
            count += self.connection.count_matching_text(
                "SELECT json_extract(fact_json,'$.draft.payload.request_id')
                 FROM timeline_events
                 WHERE branch_id=?1 AND sequence<=?2 AND sequence>?4
                   AND json_extract(fact_json,'$.draft.actor')=?3
                   AND json_extract(fact_json,'$.draft.actor') IS NOT NULL
                   AND json_extract(fact_json,'$.draft.kind')='CharacterMessage'
                   AND json_type(fact_json,'$.draft.payload.request_id')='text'",
                &[
                    &branch.0.to_string(),
                    &cutoff.to_string(),
                    character.as_str(),
                    &after.to_string(),
                ],
                |id| Uuid::parse_str(id).is_ok(),
            )?;
        }
        Ok(count)
    }

    fn latest_reset(&self, character: CharacterId) -> Result<u64, TimelineError> {
        let reset = self.max_position("timeline_resets", character, None)?;
        let mut changed = None;
        for (branch, cutoff) in &self.lineage {
            let rows = self.connection.query(
                "SELECT max(sequence) FROM timeline_knowledge_epochs WHERE branch_id=? AND character_id=? AND sequence<=?",
                &[&branch.0.to_string(), &character.to_string(), &cutoff.to_string()],
            )?;
            if let Some(row) = rows.first()
                && !row[0].is_empty()
            {
                let position = parse_u64(&row[0])?;
                changed = Some(changed.map_or(position, |previous: u64| previous.max(position)));
            }
        }
        Ok(reset.unwrap_or(0).max(changed.unwrap_or(0)))
    }

    fn max_forget(
        &self,
        character: CharacterId,
        event: EventId,
    ) -> Result<Option<u64>, TimelineError> {
        let mut maximum = None;
        for (branch, cutoff) in &self.lineage {
            let rows = self.connection.query(
                "SELECT max(sequence) FROM timeline_knowledge_forgets WHERE branch_id=? AND character_id=? AND event_id=? AND sequence<=?",
                &[&branch.0.to_string(), &character.to_string(), &event.0.to_string(), &cutoff.to_string()],
            )?;
            if let Some(row) = rows.first()
                && !row[0].is_empty()
            {
                let position = parse_u64(&row[0])?;
                maximum = Some(maximum.map_or(position, |previous: u64| previous.max(position)));
            }
        }
        Ok(maximum)
    }

    fn max_position(
        &self,
        table: &str,
        character: CharacterId,
        event: Option<EventId>,
    ) -> Result<Option<u64>, TimelineError> {
        let mut maximum = None;
        for (branch, cutoff) in &self.lineage {
            let id = branch.0.to_string();
            let ceiling = cutoff.to_string();
            let character = character.to_string();
            let rows = if let Some(event) = event {
                self.connection.query("SELECT max(sequence) FROM timeline_acquisitions WHERE branch_id=? AND character_id=? AND event_id=? AND sequence<=?",
                    &[&id,&character,&event.0.to_string(),&ceiling])?
            } else {
                debug_assert_eq!(table, "timeline_resets");
                self.connection.query("SELECT max(sequence) FROM timeline_resets WHERE branch_id=? AND character_id=? AND sequence<=?",
                    &[&id,&character,&ceiling])?
            };
            if let Some(row) = rows.first()
                && !row[0].is_empty()
            {
                let position = parse_u64(&row[0])?;
                maximum = Some(maximum.map_or(position, |old: u64| old.max(position)));
            }
        }
        Ok(maximum)
    }
}

impl WorldLookup for IndexedWorld<'_> {
    fn memories(
        &self,
        character: CharacterId,
    ) -> Result<crate::memory::CharacterMemories, TimelineError> {
        let (branch, through) = self.lineage.first().ok_or(TimelineError::NotFound)?;
        let facts = read_page(
            self.connection,
            *branch,
            0,
            Some(*through),
            i64::MAX as usize,
            None,
        )?;
        crate::timeline::character_projection::character_memories_at(&facts, character)
    }
    fn kind(&self, event: EventId) -> Result<Option<EventKind>, TimelineError> {
        for (branch, cutoff) in &self.lineage {
            let rows = self.connection.query("SELECT kind_json FROM timeline_fact_keys WHERE branch_id=? AND event_id=? AND sequence<=? ORDER BY sequence DESC LIMIT 1",
                &[&branch.0.to_string(),&event.0.to_string(),&cutoff.to_string()])?;
            if let Some(row) = rows.first() {
                return Ok(Some(decode(&row[0])?));
            }
        }
        Ok(None)
    }
    fn has_external(&self, external: &str) -> Result<bool, TimelineError> {
        for (branch, cutoff) in &self.lineage {
            if !self.connection.query("SELECT 1 FROM timeline_fact_keys WHERE branch_id=? AND external_id=? AND sequence<=? LIMIT 1",
                &[&branch.0.to_string(),external,&cutoff.to_string()])?.is_empty() { return Ok(true); }
        }
        Ok(false)
    }
    fn knows(&self, character: CharacterId, event: EventId) -> Result<bool, TimelineError> {
        let acquired = self.max_position("timeline_acquisitions", character, Some(event))?;
        let reset = self.max_position("timeline_resets", character, None)?;
        let forgotten = self.max_forget(character, event)?;
        Ok(acquired.is_some_and(|position| {
            reset.is_none_or(|reset| position >= reset)
                && forgotten.is_none_or(|forgotten| position > forgotten)
        }))
    }
}

fn save_branch(
    connection: &Connection,
    store: &TimelineStore,
    branch_id: BranchId,
) -> Result<(), TimelineError> {
    let branch = store
        .persisted_branches()
        .into_iter()
        .find(|branch| branch.info.id == branch_id)
        .ok_or(TimelineError::NotFound)?;
    let info = branch.info;
    let branch_id = info.id.0.to_string();
    let session_id = info.session_id.0.to_string();
    let parent = info.parent.map(|id| id.0.to_string()).unwrap_or_default();
    let fork = info.fork_sequence.to_string();
    let head = info.head_sequence.to_string();
    let checkpoint = info
        .checkpoint
        .map(|id| id.0.to_string())
        .unwrap_or_default();
    connection.write("INSERT INTO timeline_branches(branch_id,session_id,parent_id,fork_sequence,head_sequence,checkpoint_id) VALUES (?, ?, nullif(?,''), ?, ?, nullif(?,'')) ON CONFLICT(branch_id) DO UPDATE SET head_sequence=excluded.head_sequence", &[&branch_id, &session_id, &parent, &fork, &head, &checkpoint])?;
    for table in [
        "timeline_fact_keys",
        "timeline_acquisitions",
        "timeline_resets",
    ] {
        connection.write(
            &format!("DELETE FROM {table} WHERE branch_id=?"),
            &[&branch_id],
        )?;
    }
    connection.write(
        "DELETE FROM timeline_events WHERE branch_id=?",
        &[&branch_id],
    )?;
    for fact in &branch.events {
        connection.write(
            "INSERT INTO timeline_events(branch_id,sequence,fact_json) VALUES(?, ?, ?)",
            &[&branch_id, &fact.sequence.to_string(), &encode(fact)?],
        )?;
        index_fact(connection, fact)?;
        for observer in &fact.draft.observers {
            connection.write(
                "INSERT INTO timeline_observers(branch_id,sequence,character_id) VALUES(?, ?, ?)",
                &[
                    &branch_id,
                    &fact.sequence.to_string(),
                    &observer.to_string(),
                ],
            )?;
        }
    }
    connection.write(
        "DELETE FROM timeline_receipts WHERE branch_id=?",
        &[&branch_id],
    )?;
    for (key, receipt) in &branch.receipts {
        connection.write(
            "INSERT INTO timeline_receipts(branch_id,operation_key,receipt_json) VALUES(?, ?, ?)",
            &[&branch_id, key, &encode(receipt)?],
        )?;
    }
    Ok(())
}

fn save_indexed_append(
    connection: &Connection,
    branch: BranchId,
    previous_head: u64,
    key: &str,
    receipt: &Receipt,
) -> Result<(), TimelineError> {
    let id = branch.0.to_string();
    let head = previous_head
        .checked_add(receipt.result().len() as u64)
        .ok_or(TimelineError::Invalid("sequence overflow"))?;
    connection.write(
        "UPDATE timeline_branches SET head_sequence=? WHERE branch_id=? AND head_sequence=?",
        &[&head.to_string(), &id, &previous_head.to_string()],
    )?;
    for fact in receipt.result() {
        connection.write(
            "INSERT INTO timeline_events(branch_id,sequence,fact_json) VALUES(?,?,?)",
            &[&id, &fact.sequence.to_string(), &encode(fact)?],
        )?;
        for observer in &fact.draft.observers {
            connection.write(
                "INSERT INTO timeline_observers(branch_id,sequence,character_id) VALUES(?,?,?)",
                &[&id, &fact.sequence.to_string(), &observer.to_string()],
            )?;
        }
        index_fact(connection, fact)?;
    }
    connection.write(
        "INSERT INTO timeline_receipts(branch_id,operation_key,receipt_json) VALUES(?,?,?)",
        &[&id, key, &encode(receipt)?],
    )?;
    Ok(())
}

fn read_page(
    conn: &Connection,
    branch: BranchId,
    after: u64,
    through: Option<u64>,
    limit: usize,
    observer: Option<CharacterId>,
) -> Result<Vec<TimelineFact>, TimelineError> {
    if limit == 0 {
        return Err(TimelineError::Invalid("read limit must be positive"));
    }
    let mut branches = Vec::new();
    let mut next = Some(branch);
    let mut ceiling = through;
    let mut visited = std::collections::HashSet::new();
    while let Some(id) = next {
        if !visited.insert(id) {
            return Err(storage("cyclic branch lineage"));
        }
        let rows = conn.query(
            "SELECT ifnull(parent_id,''),fork_sequence,head_sequence FROM timeline_branches WHERE branch_id=?",
            &[&id.0.to_string()],
        )?;
        let [row] = rows.as_slice() else {
            return Err(TimelineError::NotFound);
        };
        let fork = parse_u64(&row[1])?;
        let head = parse_u64(&row[2])?;
        let current = ceiling.unwrap_or(head);
        if id == branch && current > head {
            return Err(TimelineError::Invalid("read position exceeds branch head"));
        }
        branches.push((id, fork, current.min(head)));
        ceiling = Some(current.min(fork));
        next = if row[0].is_empty() {
            None
        } else {
            Some(BranchId(parse_uuid(&row[0])?))
        };
    }
    let mut results = Vec::new();
    for (id, fork, ceiling) in branches.into_iter().rev() {
        let remaining = limit - results.len();
        if remaining == 0 {
            break;
        }
        let id = id.0.to_string();
        let lower = fork.max(after).to_string();
        let ceiling = ceiling.to_string();
        let limit = remaining.to_string();
        let rows = if let Some(observer) = observer {
            conn.query(
                "SELECT e.fact_json FROM timeline_events e WHERE e.branch_id=? AND e.sequence>? AND e.sequence<=? AND EXISTS(SELECT 1 FROM timeline_observers o WHERE o.branch_id=e.branch_id AND o.sequence=e.sequence AND o.character_id=?) ORDER BY e.sequence LIMIT ?",
                &[&id, &lower, &ceiling, &observer.to_string(), &limit],
            )?
        } else {
            conn.query(
                "SELECT fact_json FROM timeline_events WHERE branch_id=? AND sequence>? AND sequence<=? ORDER BY sequence LIMIT ?",
                &[&id, &lower, &ceiling, &limit],
            )?
        };
        for row in rows {
            results.push(decode(&row[0])?);
        }
    }
    Ok(results)
}

#[derive(Clone, Copy)]
enum WriteScope {
    Gameplay,
    Sandbox,
}

impl SqliteTimelineRepository {
    fn append_inner(
        &mut self,
        branch: BranchId,
        expected_head: u64,
        key: &str,
        command: Value,
        drafts: Vec<EventDraft>,
        guard: Option<(AppendGuard, WriteScope)>,
    ) -> Result<Vec<TimelineFact>, TimelineError> {
        if self.view != RepositoryView::Main && guard.is_none() {
            return Err(TimelineError::Conflict);
        }
        let connection = Connection::open_existing(&self.path)?;
        connection.exec("BEGIN IMMEDIATE")?;
        let result = (|| {
            let current_revision = revision(&connection)?;
            let info = branch_info(&connection, branch)?;
            let world = IndexedWorld::new(&connection, branch)?;
            if let Some((guard, scope)) = guard {
                let current = self.write_selection(&connection, scope)?;
                if current
                    != Some(TimelineSelection {
                        branch_id: branch,
                        generation: guard.selection_generation,
                    })
                {
                    return Err(TimelineError::ConcurrentWrite);
                }
                if let Some((character, epoch, trigger)) = guard.context {
                    if world.latest_reset(character)? != epoch {
                        return Err(TimelineError::ConcurrentWrite);
                    }
                    if let Some(event) = trigger
                        && !world.knows(character, event)?
                    {
                        return Err(TimelineError::ConcurrentWrite);
                    }
                }
            }
            unity_sessions::guard_primary_append(
                &connection,
                info,
                guard.map(|(g, _)| g),
                key,
                &drafts,
                &world,
            )?;
            if let Some((guard, _)) = guard
                && let Some((character, expected_revision)) = guard.accepted_reply_revision
                && world.count_replies(character)? != expected_revision
            {
                return Err(TimelineError::ConcurrentWrite);
            }
            if key.is_empty() || key.trim() != key {
                return Err(TimelineError::Invalid(
                    "operation key must be canonical and nonempty",
                ));
            }
            if !command.is_object() {
                return Err(TimelineError::Invalid(
                    "operation command must be an object",
                ));
            }
            let rows = connection.query(
                "SELECT receipt_json FROM timeline_receipts WHERE branch_id=? AND operation_key=?",
                &[&branch.0.to_string(), key],
            )?;
            if let Some(row) = rows.first() {
                let receipt: Receipt = decode(&row[0])?;
                return if receipt.matches(&command, &drafts) {
                    Ok((receipt.result().to_vec(), false))
                } else {
                    Err(TimelineError::Conflict)
                };
            }
            if info.head_sequence != expected_head {
                return Err(TimelineError::ConcurrentWrite);
            }
            if let Some(marker) = drafts
                .iter()
                .find(|draft| draft.kind == EventKind::RegenerateAdmitted)
            {
                let admitted =
                    crate::timeline::regenerate_receipt::SameBranchRegenerateReceipt::from_fact(
                        marker,
                    )?;
                let session_id = info.session_id.0.to_string();
                let request = admitted.request.0.to_string();
                let existing = connection.query(
                    "SELECT 1 FROM timeline_events e JOIN timeline_branches b ON b.branch_id=e.branch_id WHERE b.session_id=? AND (json_extract(e.fact_json,'$.draft.payload.same_branch_regenerate_admission.request')=? OR json_extract(e.fact_json,'$.draft.payload.regenerate_admission.request')=?) LIMIT 1",
                    &[&session_id, &request, &request],
                )?;
                if !existing.is_empty() {
                    return Err(TimelineError::Conflict);
                }
            }
            if world.needs_regenerate_history(&drafts)? {
                let existing = read_page(&connection, branch, 0, None, i64::MAX as usize, None)?;
                crate::timeline::domain::validate_regenerate_transition(
                    branch, &existing, &drafts,
                )?;
            }
            let facts = TimelineStore::validate_batch(info, expected_head, &drafts, &world)?;
            let receipt = Receipt::new(command, drafts, facts.clone());
            save_indexed_append(&connection, branch, expected_head, key, &receipt)?;
            advance_revision(&connection, current_revision)?;
            Ok((facts, true))
        })();
        match result {
            Ok((facts, changed)) => {
                self.commit_observed(&connection, changed)?;
                Ok(facts)
            }
            Err(error) => {
                connection.exec("ROLLBACK")?;
                Err(error)
            }
        }
    }
}

impl TimelineRepository for SqliteTimelineRepository {
    fn inspect_events(
        &self,
        character: CharacterId,
        active: BranchId,
        requested: Option<crate::timeline::domain::inspection::EventTarget>,
    ) -> Result<crate::timeline::domain::inspection::EventInspection, TimelineError> {
        self.read_event_inspection(character, active, requested)
    }

    fn create_session(
        &mut self,
        session: SessionId,
        root: BranchId,
    ) -> Result<BranchInfo, TimelineError> {
        match branch_info(&self.connection()?, root) {
            Ok(info) if info.parent.is_none() && info.session_id == session => return Ok(info),
            Ok(_) => return Err(TimelineError::Conflict),
            Err(TimelineError::NotFound) => {}
            Err(error) => return Err(error),
        }
        self.with_write(|connection, store| {
            let already_exists = store.branch(root).is_ok();
            let info = store.create_session(session, root)?;
            if !already_exists {
                save_session_root(connection, store, session, root)?;
            }
            Ok(info)
        })
    }
    fn owners(&self, session: SessionId) -> Result<Vec<CharacterOwner>, TimelineError> {
        self.read_snapshot(|connection| read_actors(connection, session))
    }
    fn bind_owner(&mut self, owner: CharacterOwner) -> Result<(), TimelineError> {
        self.with_write(|connection, _store| {
            insert_actor(connection, owner)?;
            match read_actor(connection, owner.actor())? {
                Some(stored) if stored == owner => Ok(()),
                _ => Err(TimelineError::Conflict),
            }
        })
    }
    fn ensure_primary_owner(
        &mut self,
        session: SessionId,
        template: CharacterId,
    ) -> Result<CharacterOwner, TimelineError> {
        self.with_write(|connection, _store| {
            if let Some(owner) = read_primary_actor(connection, session, template)? {
                return Ok(owner);
            }
            let owner = CharacterOwner::primary(ActorKey::new(session, ActorId::new()), template);
            insert_actor(connection, owner)?;
            Ok(owner)
        })
    }
    fn branch(&self, id: BranchId) -> Result<BranchInfo, TimelineError> {
        self.read_snapshot(|connection| branch_info(connection, id))
    }
    fn regenerate_admission_branches(
        &self,
        session: SessionId,
        character: CharacterId,
    ) -> Result<Vec<BranchId>, TimelineError> {
        self.read_snapshot(|connection| {
            let rows = connection.query(
                "SELECT b.branch_id,e.fact_json FROM timeline_branches b JOIN timeline_events e ON e.branch_id=b.branch_id AND e.sequence=b.fork_sequence+1 WHERE b.session_id=? AND b.parent_id IS NOT NULL ORDER BY b.branch_id",
                &[&session.0.to_string()],
            )?;
            let mut result = Vec::new();
            for row in rows {
                let branch = BranchId(parse_uuid(&row[0])?);
                let marker: TimelineFact = decode(&row[1])?;
                if marker.branch_id != branch || marker.draft.kind != EventKind::BranchCreated {
                    return Err(TimelineError::Invalid("invalid fork marker"));
                }
                if let Some(receipt) = RegenerateAdmissionReceipt::from_marker(&marker.draft.payload)?
                    && receipt.character == character
                {
                    result.push(branch);
                }
            }
            Ok(result)
        })
    }
    fn regenerate_admission_branches_page(
        &self,
        session: SessionId,
        character: CharacterId,
        after: Option<BranchId>,
        limit: usize,
    ) -> Result<Vec<BranchId>, TimelineError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        self.read_snapshot(|connection| {
            let rows = connection.query(
                "SELECT e.branch_id,e.fact_json FROM timeline_events e INDEXED BY timeline_regenerate_markers_by_character JOIN timeline_branches b ON b.branch_id=e.branch_id WHERE json_extract(e.fact_json,'$.draft.payload.regenerate_admission.character')=? AND json_extract(e.fact_json,'$.draft.payload.regenerate_admission.character') IS NOT NULL AND e.branch_id>? AND b.session_id=? AND b.parent_id IS NOT NULL AND e.sequence=b.fork_sequence+1 ORDER BY e.branch_id LIMIT ?",
                &[character.as_str(), &after.map_or_else(String::new, |branch| branch.0.to_string()), &session.0.to_string(), &limit.to_string()],
            )?;
            rows.into_iter().map(|row| {
                let branch = BranchId(parse_uuid(&row[0])?);
                let marker: TimelineFact = decode(&row[1])?;
                if marker.branch_id != branch || marker.draft.kind != EventKind::BranchCreated {
                    return Err(TimelineError::Invalid("invalid indexed admission marker"));
                }
                let receipt = RegenerateAdmissionReceipt::from_marker(&marker.draft.payload)?
                    .ok_or(TimelineError::Invalid("missing indexed regenerate receipt"))?;
                if receipt.character != character || receipt.child_branch != branch {
                    return Err(TimelineError::Invalid("indexed admission identity mismatch"));
                }
                Ok(branch)
            }).collect()
        })
    }
    fn regenerate_admission_request_duplicate(
        &self,
        session: SessionId,
        child: BranchId,
        request: Uuid,
    ) -> Result<bool, TimelineError> {
        self.read_snapshot(|connection| {
            let rows = connection.query(
                "SELECT e.branch_id FROM timeline_events e INDEXED BY timeline_regenerate_markers_by_request JOIN timeline_branches b ON b.branch_id=e.branch_id WHERE json_extract(e.fact_json,'$.draft.payload.regenerate_admission.request')=? AND json_extract(e.fact_json,'$.draft.payload.regenerate_admission.request') IS NOT NULL AND b.session_id=? AND b.parent_id IS NOT NULL AND e.sequence=b.fork_sequence+1 AND e.branch_id<>? LIMIT 1",
                &[&request.to_string(), &session.0.to_string(), &child.0.to_string()],
            )?;
            Ok(!rows.is_empty())
        })
    }
    fn accepted_reply_at(
        &self,
        branch: BranchId,
        character: CharacterId,
        request: Uuid,
        through: Option<u64>,
    ) -> Result<Option<TimelineFact>, TimelineError> {
        self.read_snapshot(|connection| {
            let lineage = IndexedWorld::through(connection, branch, through)?;
            let mut accepted = None;
            for (local_branch, ceiling) in lineage.lineage.iter().rev() {
                let historical_ceiling = (*ceiling).min(through.unwrap_or(u64::MAX));
                let rows = connection.query(
                    "SELECT fact_json FROM timeline_events WHERE branch_id=? AND json_extract(fact_json,'$.draft.payload.request_id')=? AND json_extract(fact_json,'$.draft.payload.request_id') IS NOT NULL AND sequence<=? ORDER BY sequence",
                    &[
                        &local_branch.0.to_string(),
                        &request.to_string(),
                        &historical_ceiling.to_string(),
                    ],
                )?;
                for row in rows {
                    let fact: TimelineFact = decode(&row[0])?;
                    if crate::timeline::domain::accepted_reply_request(&fact, character)
                        == Some(request)
                        && accepted.replace(fact).is_some() {
                            return Err(TimelineError::Conflict);
                        }
                }
            }
            Ok(accepted)
        })
    }
    fn regenerate_request_facts(
        &self,
        branch: BranchId,
        request: Uuid,
    ) -> Result<Vec<TimelineFact>, TimelineError> {
        self.read_snapshot(|connection| {
            let info = branch_info(connection, branch)?;
            let rows = connection.query(
                "SELECT fact_json FROM timeline_events WHERE branch_id=? AND json_extract(fact_json,'$.draft.payload.request_id')=? AND json_extract(fact_json,'$.draft.payload.request_id') IS NOT NULL ORDER BY sequence",
                &[&branch.0.to_string(), &request.to_string()],
            )?;
            rows.into_iter()
                .map(|row| {
                    let fact: TimelineFact = decode(&row[0])?;
                    if fact.branch_id != branch || fact.sequence > info.head_sequence {
                        return Err(TimelineError::Invalid(
                            "indexed regenerate fact is outside admitted branch",
                        ));
                    }
                    Ok(fact)
                })
                .collect()
        })
    }
    fn enumeration_revision(&self) -> Result<Option<u64>, TimelineError> {
        self.read_snapshot(revision).map(Some)
    }
    fn world(&self, id: BranchId) -> Result<Vec<TimelineFact>, TimelineError> {
        self.read_snapshot(|connection| read_page(connection, id, 0, None, i64::MAX as usize, None))
    }
    fn event(&self, branch: BranchId, id: EventId) -> Result<TimelineFact, TimelineError> {
        self.read_snapshot(|connection| IndexedWorld::new(connection, branch)?.fact(id))
    }
    fn read(
        &self,
        branch: BranchId,
        after: u64,
        through: Option<u64>,
        limit: usize,
        observer: Option<CharacterId>,
    ) -> Result<Vec<TimelineFact>, TimelineError> {
        self.read_snapshot(|conn| read_page(conn, branch, after, through, limit, observer))
    }
    fn append(
        &mut self,
        branch: BranchId,
        expected_head: u64,
        key: &str,
        command: Value,
        drafts: Vec<EventDraft>,
    ) -> Result<Vec<TimelineFact>, TimelineError> {
        self.append_inner(branch, expected_head, key, command, drafts, None)
    }
    fn append_guarded(
        &mut self,
        branch: BranchId,
        expected_head: u64,
        key: &str,
        command: Value,
        drafts: Vec<EventDraft>,
        guard: AppendGuard,
    ) -> Result<Vec<TimelineFact>, TimelineError> {
        self.append_inner(
            branch,
            expected_head,
            key,
            command,
            drafts,
            Some((guard, WriteScope::Gameplay)),
        )
    }
    fn append_sandbox(
        &mut self,
        branch: BranchId,
        expected_head: u64,
        key: &str,
        command: Value,
        drafts: Vec<EventDraft>,
        guard: AppendGuard,
    ) -> Result<Vec<TimelineFact>, TimelineError> {
        self.append_inner(
            branch,
            expected_head,
            key,
            command,
            drafts,
            Some((guard, WriteScope::Sandbox)),
        )
    }
    fn context_epoch_at(
        &self,
        branch: BranchId,
        character: CharacterId,
        through: Option<u64>,
    ) -> Result<u64, TimelineError> {
        self.read_snapshot(|connection| {
            IndexedWorld::through(connection, branch, through)?.latest_reset(character)
        })
    }
    fn fork(
        &mut self,
        parent: BranchId,
        checkpoint: EventId,
        child: BranchId,
    ) -> Result<BranchInfo, TimelineError> {
        self.with_write(|connection, store| {
            views::guard_branch_change(connection, parent)?;
            let already_exists = store.branch(child).is_ok();
            let info = store.fork(parent, checkpoint, child)?;
            if !already_exists {
                save_branch(connection, store, child)?;
            }
            Ok(info)
        })
    }
    fn fork_at_player_input(
        &mut self,
        parent: BranchId,
        input: EventId,
        character: CharacterId,
        child: BranchId,
    ) -> Result<BranchInfo, TimelineError> {
        self.with_write(|connection, store| {
            views::guard_branch_change(connection, parent)?;
            let info = store.fork_at_player_input(parent, input, character, child)?;
            save_branch(connection, store, child)?;
            Ok(info)
        })
    }
    fn fork_at_regenerate_input(
        &mut self,
        parent: BranchId,
        input: EventId,
        character: CharacterId,
        child: BranchId,
        receipt: &RegenerateAdmissionReceipt,
    ) -> Result<BranchInfo, TimelineError> {
        self.with_write(|connection, store| {
            views::guard_branch_change(connection, parent)?;
            let info = store.fork_at_regenerate_input(parent, input, character, child, receipt)?;
            save_branch(connection, store, child)?;
            Ok(info)
        })
    }
    fn view(
        &self,
        branch: BranchId,
        character: CharacterId,
        through: Option<u64>,
    ) -> Result<Vec<KnownEvent>, TimelineError> {
        self.read_snapshot(|connection| {
            IndexedWorld::through(connection, branch, through)?.view(character)
        })
    }
    fn knows(
        &self,
        branch: BranchId,
        character: CharacterId,
        event: EventId,
        through: Option<u64>,
    ) -> Result<bool, TimelineError> {
        self.read_snapshot(|connection| {
            IndexedWorld::through(connection, branch, through)?.knows(character, event)
        })
    }
}

fn read_selection(connection: &Connection) -> Result<Option<TimelineSelection>, TimelineError> {
    let rows = connection.query(
        "SELECT branch_id, generation FROM timeline_active_selection WHERE slot='core'",
        &[],
    )?;
    match rows.as_slice() {
        [] => Ok(None),
        [row] => Ok(Some(TimelineSelection {
            branch_id: BranchId(parse_uuid(&row[0])?),
            generation: parse_u64(&row[1])?,
        })),
        _ => Err(storage("duplicate active timeline selection")),
    }
}

fn select_branch_in_transaction(
    connection: &Connection,
    branch: BranchId,
    expected: Option<TimelineSelection>,
) -> Result<TimelineSelection, TimelineError> {
    branch_info(connection, branch)?;
    let current = read_selection(connection)?;
    if current != expected {
        return Err(TimelineError::ConcurrentWrite);
    }
    let generation = current
        .map_or(Some(1), |value| value.generation.checked_add(1))
        .filter(|value| *value <= i64::MAX as u64)
        .ok_or(TimelineError::Invalid("selection generation overflow"))?;
    views::remember_sandbox(connection, branch)?;
    connection.write(
        "INSERT INTO timeline_active_selection(slot,branch_id,generation) VALUES('core', ?, ?) ON CONFLICT(slot) DO UPDATE SET branch_id=excluded.branch_id,generation=excluded.generation",
        &[&branch.0.to_string(), &generation.to_string()],
    )?;
    Ok(TimelineSelection {
        branch_id: branch,
        generation,
    })
}

impl TimelineSelectionRepository for SqliteTimelineRepository {
    fn selection(&self) -> Result<Option<TimelineSelection>, TimelineError> {
        self.read_snapshot(|db| self.view_selection(db))
    }

    fn select_branch(
        &mut self,
        branch: BranchId,
        expected: Option<TimelineSelection>,
    ) -> Result<TimelineSelection, TimelineError> {
        self.require_main()?;
        let connection = self.connection()?;
        connection.exec("BEGIN IMMEDIATE")?;
        let result = views::guard_branch_change(&connection, branch)
            .and_then(|()| select_branch_in_transaction(&connection, branch, expected));
        if result.is_ok() {
            self.commit_observed(&connection, true)?;
        } else {
            connection.exec("ROLLBACK")?;
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct TestDb(PathBuf);
    impl TestDb {
        fn new() -> Self {
            Self(
                std::env::temp_dir()
                    .join(format!("neuromita-sqlite-failure-{}.db", Uuid::new_v4())),
            )
        }
    }
    impl Drop for TestDb {
        fn drop(&mut self) {
            for suffix in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{}", self.0.display(), suffix));
            }
        }
    }

    #[test]
    fn session_reader_reuses_only_idle_handles_and_observes_foreign_commits() {
        let db = TestDb::new();
        let mut reader = SqliteTimelineRepository::open(&db.0).unwrap();
        let mut writer = SqliteTimelineRepository::open(&db.0).unwrap();
        let branch = BranchId::new();
        writer.create_session(SessionId::new(), branch).unwrap();
        reader.enable_session_reader();
        let idle = || reader.reader.as_ref().unwrap().has_idle_connection();
        let peer = reader.clone();
        assert_eq!(reader.branch(branch).unwrap().head_sequence, 0);
        assert!(idle());
        reader
            .read_snapshot(|db| {
                assert!(!idle());
                assert_eq!(branch_info(db, branch)?.head_sequence, 0);
                writer.append(branch, 0, "external", json!({}), vec![checkpoint()])?;
                assert_eq!(peer.branch(branch)?.head_sequence, 1);
                assert_eq!(branch_info(db, branch)?.head_sequence, 0);
                Ok(())
            })
            .unwrap();
        assert_eq!(reader.branch(branch).unwrap().head_sequence, 1);
        assert!(
            reader
                .read_snapshot(|db| db.exec("CREATE TABLE must_be_readonly (id INTEGER)"))
                .is_err()
        );
        assert!(!idle());
        assert_eq!(reader.branch(branch).unwrap().head_sequence, 1);
    }

    #[test]
    fn commit_observation_covers_append_selection_and_fork_after_success_only() {
        let db = TestDb::new();
        let mut owner = SqliteTimelineRepository::open(&db.0).unwrap();
        let (send, mut updates) = tokio::sync::watch::channel(());
        owner.attach_commit_observer(send);
        let parent = BranchId::new();
        owner.create_session(SessionId::new(), parent).unwrap();
        assert!(updates.has_changed().unwrap());
        updates.borrow_and_update();
        let mut selection_owner = owner.clone();
        let selected = selection_owner.select_branch(parent, None).unwrap();
        assert!(updates.has_changed().unwrap());
        updates.borrow_and_update();
        let mark = checkpoint();
        let checkpoint_id = mark.id;
        owner
            .append(parent, 0, "mark", json!({}), vec![mark.clone()])
            .unwrap();
        assert!(updates.has_changed().unwrap());
        updates.borrow_and_update();
        owner
            .append(parent, 0, "mark", json!({}), vec![mark])
            .unwrap();
        assert!(!updates.has_changed().unwrap());
        assert!(
            owner
                .append(parent, 0, "stale", json!({}), vec![checkpoint()])
                .is_err()
        );
        assert!(!updates.has_changed().unwrap());
        let connection = Connection::open(&db.0).unwrap();
        connection.exec("CREATE TRIGGER deny_observed_commit BEFORE INSERT ON timeline_events BEGIN SELECT RAISE(ABORT, 'injected'); END").unwrap();
        assert!(
            owner
                .append(parent, 1, "fail", json!({}), vec![checkpoint()])
                .is_err()
        );
        assert!(!updates.has_changed().unwrap());
        connection
            .exec("DROP TRIGGER deny_observed_commit")
            .unwrap();
        let child = BranchId::new();
        let next = selection_owner
            .fork_and_select_checkpoint(parent, 1, checkpoint_id, child, selected)
            .unwrap();
        assert!(updates.has_changed().unwrap());
        updates.borrow_and_update();
        assert_eq!(owner.selection().unwrap(), Some(next));
        assert!(
            selection_owner
                .select_branch(parent, Some(selected))
                .is_err()
        );
        assert!(!updates.has_changed().unwrap());
        owner.rebuild_derived_indexes().unwrap();
        assert!(!updates.has_changed().unwrap());
    }

    #[test]
    fn dispatch_reservation_blocks_independent_sqlite_writer_until_release() {
        use crate::timeline::selection::{SessionWorkspace, TimelineSelectionRepository};
        use std::sync::mpsc;
        use std::time::Duration;

        let path = TestDb::new();
        let mut owner = SqliteTimelineRepository::open(&path.0).unwrap();
        let session = SessionId::new();
        let branch = BranchId::new();
        owner.create_session(session, branch).unwrap();
        let selected = owner.select_branch(branch, None).unwrap();
        let turn = SessionWorkspace::from_selection(selected)
            .capture(&owner, CharacterId::Crazy, None)
            .unwrap();
        let mut foreign = SqliteTimelineRepository::open(&path.0).unwrap();
        let lease = owner.admit_knowledge_dispatch(turn, &[]).unwrap();
        let (started, entered) = mpsc::channel();
        let (finished, completed) = mpsc::channel();
        let handle = std::thread::spawn(move || {
            started.send(()).unwrap();
            let result = foreign.select_branch(branch, Some(selected));
            finished.send(result).unwrap();
        });
        entered.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(matches!(
            completed.recv_timeout(Duration::from_millis(150)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        drop(lease);
        let next = completed
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .unwrap();
        handle.join().unwrap();
        assert!(next.generation > selected.generation);
        assert!(matches!(
            owner.admit_knowledge_dispatch(turn, &[]),
            Err(TimelineError::ConcurrentWrite)
        ));
    }

    #[test]
    fn foreign_selection_before_dispatch_is_rejected_at_sqlite_boundary() {
        use crate::timeline::selection::{SessionWorkspace, TimelineSelectionRepository};

        let path = TestDb::new();
        let mut owner = SqliteTimelineRepository::open(&path.0).unwrap();
        let branch = BranchId::new();
        let session = SessionId::new();
        owner.create_session(session, branch).unwrap();
        let selected = owner.select_branch(branch, None).unwrap();
        let turn = SessionWorkspace::from_selection(selected)
            .capture(&owner, CharacterId::Crazy, None)
            .unwrap();
        assert_eq!(
            owner
                .current_primary_turn(session, selected, CharacterId::Crazy)
                .unwrap(),
            turn
        );
        assert!(matches!(
            owner.current_primary_turn(SessionId::new(), selected, CharacterId::Crazy),
            Err(TimelineError::Conflict)
        ));
        let mut foreign = SqliteTimelineRepository::open(&path.0).unwrap();
        foreign.select_branch(branch, Some(selected)).unwrap();
        assert!(matches!(
            owner.current_primary_turn(session, selected, CharacterId::Crazy),
            Err(TimelineError::ConcurrentWrite)
        ));
        assert!(matches!(
            owner.admit_knowledge_dispatch(turn, &[]),
            Err(TimelineError::ConcurrentWrite)
        ));
    }

    #[test]
    fn stale_memory_payload_cannot_enter_provider_after_foreign_delete() {
        use crate::memory::{MemoryChange, MemoryId, MemoryPriority, MemoryRecord};
        use crate::timeline::KnowledgeDispatchSource;
        use crate::timeline::selection::{SessionWorkspace, TimelineSelectionRepository};

        let path = TestDb::new();
        let mut owner = SqliteTimelineRepository::open(&path.0).unwrap();
        let branch = BranchId::new();
        owner.create_session(SessionId::new(), branch).unwrap();
        let selected = owner.select_branch(branch, None).unwrap();
        let id = MemoryId::new();
        let mut initial = EventDraft::new(EventKind::CharacterMemoryChanged);
        initial.actor = Some(CharacterId::Crazy.to_string());
        initial.observers.insert(CharacterId::Crazy);
        initial.payload.insert(
            "change".into(),
            json!(MemoryChange::Upsert(MemoryRecord::fact(
                id,
                MemoryPriority::High,
                "private text"
            ))),
        );
        owner
            .append(branch, 0, "first-memory", json!({}), vec![initial])
            .unwrap();
        let turn = SessionWorkspace::from_selection(selected)
            .capture(&owner, CharacterId::Crazy, None)
            .unwrap();
        let evidence = [KnowledgeDispatchSource::Memory(
            id,
            "private text".to_owned(),
        )];
        drop(owner.admit_knowledge_dispatch(turn, &evidence).unwrap());

        let mut foreign = SqliteTimelineRepository::open(&path.0).unwrap();
        let mut deletion = EventDraft::new(EventKind::CharacterMemoryChanged);
        deletion.actor = Some(CharacterId::Crazy.to_string());
        deletion.observers.insert(CharacterId::Crazy);
        deletion
            .payload
            .insert("change".into(), json!(MemoryChange::Delete(id)));
        foreign
            .append(branch, 1, "delete-memory", json!({}), vec![deletion])
            .unwrap();
        assert!(matches!(
            owner.admit_knowledge_dispatch(turn, &evidence),
            Err(TimelineError::ConcurrentWrite)
        ));
    }

    #[test]
    fn forged_document_text_is_rejected_under_same_sqlite_reservation() {
        use crate::memory::{MemoryChange, MemoryId, MemoryPriority, MemoryRecord};
        use crate::timeline::KnowledgeDispatchSource;
        use crate::timeline::selection::{SessionWorkspace, TimelineSelectionRepository};

        let path = TestDb::new();
        let mut owner = SqliteTimelineRepository::open(&path.0).unwrap();
        let branch = BranchId::new();
        owner.create_session(SessionId::new(), branch).unwrap();
        let selected = owner.select_branch(branch, None).unwrap();
        let id = MemoryId::new();
        let mut initial = EventDraft::new(EventKind::CharacterMemoryChanged);
        initial.actor = Some(CharacterId::Crazy.to_string());
        initial.observers.insert(CharacterId::Crazy);
        initial.payload.insert(
            "change".into(),
            json!(MemoryChange::Upsert(MemoryRecord::fact(
                id,
                MemoryPriority::High,
                "authorized"
            ))),
        );
        owner
            .append(branch, 0, "memory", json!({}), vec![initial])
            .unwrap();
        let turn = SessionWorkspace::from_selection(selected)
            .capture(&owner, CharacterId::Crazy, None)
            .unwrap();
        let forged = [KnowledgeDispatchSource::Memory(
            id,
            "unauthorized".to_owned(),
        )];
        assert!(matches!(
            owner.admit_knowledge_dispatch(turn, &forged),
            Err(TimelineError::ConcurrentWrite)
        ));
    }

    fn memory_draft(content: &str) -> EventDraft {
        use crate::memory::{MemoryChange, MemoryId, MemoryPriority, MemoryRecord};

        let mut draft = EventDraft::new(EventKind::CharacterMemoryChanged);
        draft.actor = Some(CharacterId::Crazy.to_string());
        draft.observers.insert(CharacterId::Crazy);
        draft.payload.insert(
            "change".into(),
            json!(MemoryChange::Upsert(MemoryRecord::fact(
                MemoryId::new(),
                MemoryPriority::High,
                content,
            ))),
        );
        draft
    }

    fn checkpoint() -> EventDraft {
        let mut draft = EventDraft::new(EventKind::Checkpoint);
        draft.payload.insert("snapshot".into(), json!({}));
        draft
    }

    #[test]
    fn malformed_persisted_memory_blocks_new_memory_writes_until_repaired() {
        let db = TestDb::new();
        let mut repo = SqliteTimelineRepository::open(&db.0).unwrap();
        let branch = BranchId::new();
        repo.create_session(SessionId::new(), branch).unwrap();
        let original = repo
            .append(
                branch,
                0,
                "original-memory",
                json!({}),
                vec![memory_draft("Original fact")],
            )
            .unwrap();
        let original_json = encode(&original[0]).unwrap();
        let mut malformed = serde_json::to_value(&original[0]).unwrap();
        malformed["draft"]["payload"]["change"]["value"]["content"] = json!(" ");
        let malformed_json = encode(&malformed).unwrap();
        let conn = Connection::open(&db.0).unwrap();
        conn.write(
            "UPDATE timeline_events SET fact_json=? WHERE branch_id=? AND sequence=1",
            &[&malformed_json, &branch.0.to_string()],
        )
        .unwrap();

        drop(repo);
        let mut repo = SqliteTimelineRepository::open(&db.0).unwrap();
        let proposed = memory_draft("Second fact");
        let before_revision = revision(&conn).unwrap();
        assert_eq!(
            repo.append(
                branch,
                1,
                "second-memory",
                json!({}),
                vec![proposed.clone()],
            ),
            Err(TimelineError::Invalid("invalid memory record"))
        );
        assert_eq!(repo.branch(branch).unwrap().head_sequence, 1);
        assert_eq!(revision(&conn).unwrap(), before_revision);
        assert_eq!(
            conn.query(
                "SELECT 1 FROM timeline_receipts WHERE branch_id=? AND operation_key=?",
                &[&branch.0.to_string(), "second-memory"],
            )
            .unwrap()
            .len(),
            0
        );

        conn.write(
            "UPDATE timeline_events SET fact_json=? WHERE branch_id=? AND sequence=1",
            &[&original_json, &branch.0.to_string()],
        )
        .unwrap();
        assert_eq!(
            repo.append(branch, 1, "second-memory", json!({}), vec![proposed],)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(repo.world(branch).unwrap().len(), 2);
    }

    #[test]
    fn invalid_second_memory_change_rolls_back_entire_batch_and_allows_retry() {
        let db = TestDb::new();
        let mut repo = SqliteTimelineRepository::open(&db.0).unwrap();
        let branch = BranchId::new();
        repo.create_session(SessionId::new(), branch).unwrap();
        let valid = memory_draft("Valid fact");
        let invalid = memory_draft(" ");
        let conn = Connection::open(&db.0).unwrap();
        let before_revision = revision(&conn).unwrap();
        assert_eq!(
            repo.append(
                branch,
                0,
                "batched-memory",
                json!({}),
                vec![valid.clone(), invalid],
            ),
            Err(TimelineError::Invalid("invalid memory record"))
        );
        assert_eq!(repo.branch(branch).unwrap().head_sequence, 0);
        assert!(repo.world(branch).unwrap().is_empty());
        assert_eq!(revision(&conn).unwrap(), before_revision);
        assert!(
            conn.query("SELECT 1 FROM timeline_receipts", &[])
                .unwrap()
                .is_empty()
        );

        let committed = repo
            .append(
                branch,
                0,
                "batched-memory",
                json!({}),
                vec![valid, memory_draft("Another valid fact")],
            )
            .unwrap();
        assert_eq!(committed.len(), 2);
        assert_eq!(repo.branch(branch).unwrap().head_sequence, 2);
        drop(repo);
        assert_eq!(
            SqliteTimelineRepository::open(&db.0)
                .unwrap()
                .world(branch)
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn second_sqlite_insert_failure_rolls_back_memory_and_variables_together() {
        let db = TestDb::new();
        let mut repo = SqliteTimelineRepository::open(&db.0).unwrap();
        let branch = BranchId::new();
        repo.create_session(SessionId::new(), branch).unwrap();
        let memory = memory_draft("Durable memory");
        let mut variables = EventDraft::new(EventKind::CharacterVariablesChanged);
        variables.actor = Some(CharacterId::Crazy.to_string());
        variables.observers.insert(CharacterId::Crazy);
        variables
            .payload
            .insert("variables".into(), json!({"user_locale": "ru"}));

        let conn = Connection::open(&db.0).unwrap();
        let before_revision = revision(&conn).unwrap();
        conn.exec(
            "CREATE TRIGGER deny_second_portable_event \
             BEFORE INSERT ON timeline_events \
             WHEN NEW.sequence = 2 \
             BEGIN SELECT RAISE(ABORT, 'injected portable second insert failure'); END",
        )
        .unwrap();
        assert!(matches!(
            repo.append(
                branch,
                0,
                "portable-atomic-retry",
                json!({}),
                vec![memory.clone(), variables.clone()]
            ),
            Err(TimelineError::Storage(_))
        ));
        assert_eq!(repo.branch(branch).unwrap().head_sequence, 0);
        assert!(repo.world(branch).unwrap().is_empty());
        assert_eq!(revision(&conn).unwrap(), before_revision);
        assert!(
            conn.query("SELECT 1 FROM timeline_events", &[])
                .unwrap()
                .is_empty()
        );
        assert!(
            conn.query("SELECT 1 FROM timeline_receipts", &[])
                .unwrap()
                .is_empty()
        );

        conn.exec("DROP TRIGGER deny_second_portable_event")
            .unwrap();
        let committed = repo
            .append(
                branch,
                0,
                "portable-atomic-retry",
                json!({}),
                vec![memory, variables],
            )
            .unwrap();
        assert_eq!(committed.len(), 2);
        assert_eq!(committed[0].draft.kind, EventKind::CharacterMemoryChanged);
        assert_eq!(
            committed[1].draft.kind,
            EventKind::CharacterVariablesChanged
        );
        drop(repo);
        let reopened = SqliteTimelineRepository::open(&db.0).unwrap();
        assert_eq!(reopened.branch(branch).unwrap().head_sequence, 2);
        assert_eq!(reopened.world(branch).unwrap().len(), 2);
    }

    #[test]
    fn receipt_write_failure_rolls_back_all_portable_facts_indexes_and_head() {
        let db = TestDb::new();
        let mut repo = SqliteTimelineRepository::open(&db.0).unwrap();
        let branch = BranchId::new();
        repo.create_session(SessionId::new(), branch).unwrap();
        let memory = memory_draft("Fact before failed receipt");
        let mut variables = EventDraft::new(EventKind::CharacterVariablesChanged);
        variables.actor = Some(CharacterId::Crazy.to_string());
        variables.observers.insert(CharacterId::Crazy);
        variables
            .payload
            .insert("variables".into(), json!({"user_locale": "ru"}));

        let conn = Connection::open(&db.0).unwrap();
        let before_revision = revision(&conn).unwrap();
        conn.exec(
            "CREATE TRIGGER reject_portable_receipt \
             BEFORE INSERT ON timeline_receipts \
             WHEN NEW.operation_key = 'portable-receipt-retry' \
             BEGIN SELECT RAISE(ABORT, 'injected receipt failure'); END",
        )
        .unwrap();
        assert!(matches!(
            repo.append(
                branch,
                0,
                "portable-receipt-retry",
                json!({}),
                vec![memory.clone(), variables.clone()],
            ),
            Err(TimelineError::Storage(_))
        ));
        assert_eq!(repo.branch(branch).unwrap().head_sequence, 0);
        assert!(repo.world(branch).unwrap().is_empty());
        assert_eq!(revision(&conn).unwrap(), before_revision);
        for table in [
            "timeline_events",
            "timeline_fact_keys",
            "timeline_observers",
            "timeline_acquisitions",
            "timeline_receipts",
        ] {
            assert!(
                conn.query(&format!("SELECT 1 FROM {table}"), &[])
                    .unwrap()
                    .is_empty(),
                "{table} was not rolled back"
            );
        }
        drop(repo);
        assert_eq!(
            SqliteTimelineRepository::open(&db.0)
                .unwrap()
                .branch(branch)
                .unwrap()
                .head_sequence,
            0
        );
        conn.exec("DROP TRIGGER reject_portable_receipt").unwrap();
        let mut reopened = SqliteTimelineRepository::open(&db.0).unwrap();
        let committed = reopened
            .append(
                branch,
                0,
                "portable-receipt-retry",
                json!({}),
                vec![memory, variables],
            )
            .unwrap();
        assert_eq!(committed.len(), 2);
        assert_eq!(reopened.branch(branch).unwrap().head_sequence, 2);
        drop(reopened);
        let final_repo = SqliteTimelineRepository::open(&db.0).unwrap();
        assert_eq!(final_repo.world(branch).unwrap(), committed);
        assert_eq!(
            conn.query("SELECT 1 FROM timeline_receipts", &[])
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn explicit_rebuild_restores_missing_lookup_rows_without_changing_canonical_events() {
        let db = TestDb::new();
        let mut repo = SqliteTimelineRepository::open(&db.0).unwrap();
        let branch = BranchId::new();
        repo.create_session(SessionId::new(), branch).unwrap();
        let memory = memory_draft("Durable canonical memory");
        let memory_id = memory.id;
        let mut observed = EventDraft::new(EventKind::UnityEvent);
        observed.observers.insert(CharacterId::Kind);
        let observed_id = observed.id;
        let original = repo
            .append(
                branch,
                0,
                "canonical-pair",
                json!({}),
                vec![memory, observed],
            )
            .unwrap();
        let conn = Connection::open(&db.0).unwrap();
        let initial_revision = revision(&conn).unwrap();
        assert!(
            repo.knows(branch, CharacterId::Crazy, memory_id, None)
                .unwrap()
        );
        assert_eq!(
            repo.read(branch, 0, None, 10, Some(CharacterId::Kind))
                .unwrap()
                .len(),
            1
        );

        conn.exec("DROP TABLE timeline_fact_keys; DELETE FROM timeline_observers; DELETE FROM timeline_acquisitions; DELETE FROM timeline_resets").unwrap();
        drop(repo);
        let mut repo = SqliteTimelineRepository::open(&db.0).unwrap();
        assert_eq!(repo.event(branch, memory_id), Err(TimelineError::NotFound));
        assert!(
            !repo
                .knows(branch, CharacterId::Crazy, memory_id, None)
                .unwrap()
        );
        assert!(
            repo.read(branch, 0, None, 10, Some(CharacterId::Kind))
                .unwrap()
                .is_empty()
        );

        repo.rebuild_derived_indexes().unwrap();
        assert_eq!(revision(&conn).unwrap(), initial_revision);
        assert_eq!(repo.world(branch).unwrap(), original);
        assert_eq!(repo.event(branch, observed_id).unwrap(), original[1]);
        assert!(
            repo.knows(branch, CharacterId::Crazy, memory_id, None)
                .unwrap()
        );
        assert_eq!(
            repo.read(branch, 0, None, 10, Some(CharacterId::Kind))
                .unwrap(),
            vec![original[1].clone()]
        );
        drop(repo);
        let mut reopened = SqliteTimelineRepository::open(&db.0).unwrap();
        assert_eq!(reopened.event(branch, memory_id).unwrap(), original[0]);
        reopened.rebuild_derived_indexes().unwrap();
        assert_eq!(revision(&conn).unwrap(), initial_revision);
        assert_eq!(reopened.world(branch).unwrap(), original);
    }

    #[test]
    fn derived_rebuild_rolls_back_all_tables_on_injected_insert_failure() {
        let db = TestDb::new();
        let mut repo = SqliteTimelineRepository::open(&db.0).unwrap();
        let branch = BranchId::new();
        repo.create_session(SessionId::new(), branch).unwrap();
        let fact = repo
            .append(
                branch,
                0,
                "durable",
                json!({}),
                vec![memory_draft("Retained")],
            )
            .unwrap();
        let conn = Connection::open(&db.0).unwrap();
        let original_revision = revision(&conn).unwrap();
        conn.exec("DELETE FROM timeline_fact_keys").unwrap();
        conn.exec("CREATE TRIGGER fail_derived_rebuild BEFORE INSERT ON timeline_observers BEGIN SELECT RAISE(ABORT, 'injected rebuild failure'); END").unwrap();
        assert!(matches!(
            repo.rebuild_derived_indexes(),
            Err(TimelineError::Storage(_))
        ));
        assert!(
            conn.query("SELECT 1 FROM timeline_fact_keys", &[])
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            conn.query("SELECT 1 FROM timeline_observers", &[])
                .unwrap()
                .len(),
            1
        );
        assert_eq!(revision(&conn).unwrap(), original_revision);
        assert_eq!(repo.world(branch).unwrap(), fact);
        conn.exec("DROP TRIGGER fail_derived_rebuild").unwrap();
        repo.rebuild_derived_indexes().unwrap();
        assert_eq!(repo.event(branch, fact[0].draft.id).unwrap(), fact[0]);
        assert_eq!(revision(&conn).unwrap(), original_revision);
    }

    #[test]
    fn derived_rebuild_restores_context_reset_barrier_after_reopen() {
        let db = TestDb::new();
        let mut repo = SqliteTimelineRepository::open(&db.0).unwrap();
        let branch = BranchId::new();
        repo.create_session(SessionId::new(), branch).unwrap();
        let memory = memory_draft("Remembered before reset");
        let id = memory.id;
        repo.append(branch, 0, "acquire", json!({}), vec![memory])
            .unwrap();
        let mut reset = EventDraft::new(EventKind::CharacterContextReset);
        reset.observers.insert(CharacterId::Crazy);
        repo.append(branch, 1, "reset", json!({}), vec![reset])
            .unwrap();
        assert_eq!(repo.context_epoch(branch, CharacterId::Crazy), Ok(2));
        assert_eq!(repo.knows(branch, CharacterId::Crazy, id, None), Ok(false));

        let conn = Connection::open(&db.0).unwrap();
        let revision_before = revision(&conn).unwrap();
        conn.exec("DELETE FROM timeline_resets").unwrap();
        drop(repo);
        let mut reopened = SqliteTimelineRepository::open(&db.0).unwrap();
        assert_eq!(reopened.context_epoch(branch, CharacterId::Crazy), Ok(0));
        assert_eq!(
            reopened.knows(branch, CharacterId::Crazy, id, None),
            Ok(true)
        );
        reopened.rebuild_derived_indexes().unwrap();
        assert_eq!(reopened.context_epoch(branch, CharacterId::Crazy), Ok(2));
        assert_eq!(
            reopened.knows(branch, CharacterId::Crazy, id, None),
            Ok(false)
        );
        assert_eq!(revision(&conn).unwrap(), revision_before);
    }

    #[test]
    fn invalid_canonical_fact_blocks_rebuild_without_destroying_existing_indexes() {
        let db = TestDb::new();
        let mut repo = SqliteTimelineRepository::open(&db.0).unwrap();
        let branch = BranchId::new();
        repo.create_session(SessionId::new(), branch).unwrap();
        let facts = repo
            .append(
                branch,
                0,
                "durable",
                json!({}),
                vec![memory_draft("Canonical")],
            )
            .unwrap();
        let conn = Connection::open(&db.0).unwrap();
        let previous = conn
            .query("SELECT event_id FROM timeline_fact_keys", &[])
            .unwrap();
        let original = encode(&facts[0]).unwrap();
        conn.write(
            "UPDATE timeline_events SET fact_json=? WHERE branch_id=? AND sequence=1",
            &["{}", &branch.0.to_string()],
        )
        .unwrap();
        assert!(matches!(
            repo.rebuild_derived_indexes(),
            Err(TimelineError::Storage(_))
        ));
        assert_eq!(
            conn.query("SELECT event_id FROM timeline_fact_keys", &[])
                .unwrap(),
            previous
        );
        conn.write(
            "UPDATE timeline_events SET fact_json=? WHERE branch_id=? AND sequence=1",
            &[&original, &branch.0.to_string()],
        )
        .unwrap();
        repo.rebuild_derived_indexes().unwrap();
        assert_eq!(repo.event(branch, facts[0].draft.id).unwrap(), facts[0]);
    }

    #[test]
    fn checkpoint_fork_selection_is_one_durable_transaction() {
        let db = TestDb::new();
        let parent = BranchId::new();
        let child = BranchId::new();
        let mut repo = SqliteTimelineRepository::open(&db.0).unwrap();
        repo.create_session(SessionId::new(), parent).unwrap();
        let initial = repo.select_branch(parent, None).unwrap();
        let mut secret = EventDraft::new(EventKind::PlayerMessage);
        secret.actor = Some("player".into());
        secret.observers.insert(CharacterId::Crazy);
        secret.payload.insert(
            "media".into(),
            json!([{"asset_id": "asset-unchanged", "mime": "image/png"}]),
        );
        let original_draft = secret.clone();
        let original = secret.id;
        repo.append(parent, 0, "original", json!({}), vec![secret])
            .unwrap();
        let mark = checkpoint();
        let checkpoint_id = mark.id;
        repo.append(parent, 1, "mark", json!({}), vec![mark])
            .unwrap();
        let mut later = EventDraft::new(EventKind::CharacterContextReset);
        later.observers.insert(CharacterId::Crazy);
        repo.append(parent, 2, "later", json!({}), vec![later])
            .unwrap();
        let chosen = repo
            .fork_and_select_checkpoint(parent, 3, checkpoint_id, child, initial)
            .unwrap();
        assert_eq!(chosen.branch_id, child);
        assert_eq!(chosen.generation, initial.generation + 1);
        let reopened = SqliteTimelineRepository::open(&db.0).unwrap();
        assert_eq!(reopened.selection().unwrap(), Some(chosen));
        assert_eq!(reopened.branch(child).unwrap().fork_sequence, 2);
        assert_eq!(reopened.branch(child).unwrap().head_sequence, 3);
        assert_eq!(reopened.world(parent).unwrap().len(), 3);
        assert_eq!(reopened.world(child).unwrap().len(), 3);
        assert_eq!(
            reopened.event(child, original).unwrap().draft,
            original_draft
        );
        assert_eq!(
            reopened.knows(child, CharacterId::Crazy, original, None),
            Ok(true)
        );
        assert_eq!(
            reopened.knows(child, CharacterId::Kind, original, None),
            Ok(false)
        );
        assert_eq!(reopened.context_epoch(child, CharacterId::Crazy), Ok(0));
        assert_eq!(reopened.context_epoch(parent, CharacterId::Crazy), Ok(3));
    }

    #[test]
    fn failed_selection_insert_rolls_back_fork_and_revision() {
        let db = TestDb::new();
        let parent = BranchId::new();
        let child = BranchId::new();
        let mut repo = SqliteTimelineRepository::open(&db.0).unwrap();
        repo.create_session(SessionId::new(), parent).unwrap();
        let selection = repo.select_branch(parent, None).unwrap();
        let mark = checkpoint();
        let checkpoint_id = mark.id;
        repo.append(parent, 0, "mark", json!({}), vec![mark])
            .unwrap();
        let before = revision(&Connection::open(&db.0).unwrap()).unwrap();
        let connection = Connection::open(&db.0).unwrap();
        connection.exec("CREATE TRIGGER fail_fork_selection BEFORE UPDATE ON timeline_active_selection BEGIN SELECT RAISE(ABORT, 'selection injection'); END").unwrap();
        assert!(matches!(
            repo.fork_and_select_checkpoint(parent, 1, checkpoint_id, child, selection),
            Err(TimelineError::Storage(_))
        ));
        drop(connection);
        let reopened = SqliteTimelineRepository::open(&db.0).unwrap();
        assert_eq!(reopened.branch(child), Err(TimelineError::NotFound));
        assert_eq!(reopened.selection().unwrap(), Some(selection));
        assert_eq!(revision(&Connection::open(&db.0).unwrap()).unwrap(), before);
        Connection::open(&db.0)
            .unwrap()
            .exec("DROP TRIGGER fail_fork_selection")
            .unwrap();
        repo.fork_and_select_checkpoint(parent, 1, checkpoint_id, child, selection)
            .unwrap();
        assert!(repo.branch(child).is_ok());
    }

    #[test]
    fn checkpoint_fork_rejects_stale_head_and_aba_selection_without_mutation() {
        let db = TestDb::new();
        let parent = BranchId::new();
        let mut repo = SqliteTimelineRepository::open(&db.0).unwrap();
        repo.create_session(SessionId::new(), parent).unwrap();
        let selection = repo.select_branch(parent, None).unwrap();
        let mark = checkpoint();
        let checkpoint_id = mark.id;
        repo.append(parent, 0, "mark", json!({}), vec![mark])
            .unwrap();
        let stale_head_child = BranchId::new();
        assert_eq!(
            repo.fork_and_select_checkpoint(parent, 0, checkpoint_id, stale_head_child, selection),
            Err(TimelineError::ConcurrentWrite)
        );
        assert_eq!(repo.branch(stale_head_child), Err(TimelineError::NotFound));
        let other = BranchId::new();
        let later = repo
            .fork_and_select_checkpoint(parent, 1, checkpoint_id, other, selection)
            .unwrap();
        let again = repo.select_branch(parent, Some(later)).unwrap();
        assert_eq!(again.branch_id, parent);
        let aba_child = BranchId::new();
        assert_eq!(
            repo.fork_and_select_checkpoint(parent, 1, checkpoint_id, aba_child, selection),
            Err(TimelineError::ConcurrentWrite)
        );
        assert_eq!(repo.branch(aba_child), Err(TimelineError::NotFound));
        let ok = repo
            .fork_and_select_checkpoint(parent, 1, checkpoint_id, aba_child, again)
            .unwrap();
        assert_eq!(ok.generation, again.generation + 1);
        assert_eq!(
            repo.fork_and_select_checkpoint(parent, 1, checkpoint_id, aba_child, again),
            Err(TimelineError::ConcurrentWrite)
        );
    }

    #[test]
    fn reopen_existing_session_does_not_change_timeline_revision() {
        let db = TestDb::new();
        let session = SessionId::new();
        let branch = BranchId::new();
        let mut original = SqliteTimelineRepository::open(&db.0).unwrap();
        original.create_session(session, branch).unwrap();
        original
            .append(
                branch,
                0,
                "event",
                json!({}),
                vec![EventDraft::new(
                    crate::timeline::domain::EventKind::UnityEvent,
                )],
            )
            .unwrap();
        let before = revision(&Connection::open(&db.0).unwrap()).unwrap();
        let mut reopened = SqliteTimelineRepository::open(&db.0).unwrap();
        let (commits, listener) = tokio::sync::watch::channel(());
        reopened.attach_commit_observer(commits);
        let writer = Connection::open(&db.0).unwrap();
        writer.exec("BEGIN IMMEDIATE").unwrap();
        assert_eq!(
            reopened.open_or_create_session().unwrap(),
            (session, branch)
        );
        writer.exec("ROLLBACK").unwrap();
        assert!(!listener.has_changed().unwrap());
        assert_eq!(
            reopened
                .create_session(session, branch)
                .unwrap()
                .head_sequence,
            1
        );
        assert_eq!(revision(&Connection::open(&db.0).unwrap()).unwrap(), before);
        assert_eq!(reopened.world(branch).unwrap().len(), 1);
    }

    #[test]
    fn existing_session_still_validates_canonical_facts_before_reopen() {
        let db = TestDb::new();
        let mut repo = SqliteTimelineRepository::open(&db.0).unwrap();
        let (session, branch) = repo.open_or_create_session().unwrap();
        let connection = Connection::open(&db.0).unwrap();
        let before = revision(&connection).unwrap();
        connection
            .exec("UPDATE timeline_branches SET head_sequence=1")
            .unwrap();
        assert!(matches!(
            repo.open_or_create_session(),
            Err(TimelineError::Storage(_))
        ));
        assert_eq!(revision(&connection).unwrap(), before);
        connection
            .exec("UPDATE timeline_branches SET head_sequence=0")
            .unwrap();
        assert_eq!(repo.open_or_create_session().unwrap(), (session, branch));
    }

    #[test]
    fn indexed_append_recovers_from_sqlite_failure() {
        let db = TestDb::new();
        let mut repo = SqliteTimelineRepository::open(&db.0).unwrap();
        let branch = BranchId::new();
        repo.create_session(SessionId::new(), branch).unwrap();
        repo.append(
            branch,
            0,
            "first",
            json!({}),
            vec![EventDraft::new(
                crate::timeline::domain::EventKind::UnityEvent,
            )],
        )
        .unwrap();
        let conn = Connection::open(&db.0).unwrap();
        conn.exec("CREATE TRIGGER timeline_test_warm_fail BEFORE INSERT ON timeline_events BEGIN SELECT RAISE(ABORT, 'injected warmed failure'); END").unwrap();
        assert!(matches!(
            repo.append(
                branch,
                1,
                "retry",
                json!({}),
                vec![EventDraft::new(
                    crate::timeline::domain::EventKind::UnityEvent
                )]
            ),
            Err(TimelineError::Storage(_))
        ));
        assert_eq!(repo.branch(branch).unwrap().head_sequence, 1);
        conn.exec("DROP TRIGGER timeline_test_warm_fail").unwrap();
        repo.append(
            branch,
            1,
            "retry",
            json!({}),
            vec![EventDraft::new(
                crate::timeline::domain::EventKind::UnityEvent,
            )],
        )
        .unwrap();
        assert_eq!(repo.world(branch).unwrap().len(), 2);
    }

    #[test]
    fn version_one_database_migrates_indices_without_changing_facts() {
        let db = TestDb::new();
        let branch = BranchId::new();
        let session = SessionId::new();
        let mut first = SqliteTimelineRepository::open(&db.0).unwrap();
        first.create_session(session, branch).unwrap();
        let mut secret = EventDraft::new(EventKind::UnityEvent);
        secret.observers.insert(CharacterId::Crazy);
        secret.external_message_id = Some("source:legacy".into());
        let id = secret.id;
        let facts = first
            .append(branch, 0, "legacy", json!({}), vec![secret])
            .unwrap();
        drop(first);

        let conn = Connection::open(&db.0).unwrap();
        conn.exec("UPDATE timeline_schema SET version=1").unwrap();
        for table in [
            "timeline_fact_keys",
            "timeline_acquisitions",
            "timeline_resets",
            "timeline_knowledge_forgets",
            "timeline_knowledge_epochs",
        ] {
            conn.write(&format!("DELETE FROM {table}"), &[]).unwrap();
        }
        drop(conn);

        let mut reopened = SqliteTimelineRepository::open(&db.0).unwrap();
        assert_eq!(reopened.world(branch).unwrap(), facts);
        assert_eq!(
            reopened.knows(branch, CharacterId::Crazy, id, None),
            Ok(true)
        );
        assert_eq!(
            reopened.knows(branch, CharacterId::Kind, id, None),
            Ok(false)
        );
        let mut duplicate = EventDraft::new(EventKind::UnityEvent);
        duplicate.external_message_id = Some("source:legacy".into());
        assert_eq!(
            reopened.append(branch, 1, "collision", json!({}), vec![duplicate]),
            Err(TimelineError::Conflict)
        );
        assert_eq!(
            SqliteTimelineRepository::open(&db.0)
                .unwrap()
                .world(branch)
                .unwrap(),
            facts
        );
    }

    #[test]
    fn reply_validation_reads_only_admitted_history_in_its_lineage() {
        use crate::timeline::{SessionTimeline, TimelineConfig};
        let db = TestDb::new();
        let root = BranchId::new();
        let mut timeline = SessionTimeline::from_config(TimelineConfig::Sqlite {
            database: db.0.clone(),
            session: SessionId::new(),
            root,
        })
        .unwrap();
        let (_, child, request) =
            crate::timeline::regenerate_owner_tests::admitted_recovery_source(&mut timeline);
        let db = Connection::open_read_only(&db.0).unwrap();
        let ordinary = |id: Uuid| {
            let mut draft = EventDraft::new(EventKind::CharacterMessage);
            draft.payload.insert(
                "request_id".into(),
                json!(id.simple().to_string().to_uppercase()),
            );
            draft
        };
        let world = IndexedWorld::new(&db, child).unwrap();
        let parent = IndexedWorld::new(&db, root).unwrap();
        assert!(
            !world
                .needs_regenerate_history(&[ordinary(Uuid::new_v4())])
                .unwrap()
        );
        assert!(
            !parent
                .needs_regenerate_history(&[ordinary(request.0)])
                .unwrap()
        );
        assert!(
            world
                .needs_regenerate_history(&[ordinary(Uuid::new_v4()), ordinary(request.0)])
                .unwrap()
        );
        let before = IndexedWorld::through(&db, child, Some(1)).unwrap();
        assert!(
            !before
                .needs_regenerate_history(&[ordinary(request.0)])
                .unwrap()
        );
        assert!(
            world
                .needs_regenerate_history(&[EventDraft::new(EventKind::RegenerateAbandoned)])
                .unwrap()
        );
    }

    #[test]
    fn regenerate_dispatch_sql_abort_leaves_no_permit_and_retries_exactly_once() {
        use crate::timeline::{SessionTimeline, TimelineConfig};
        let db = TestDb::new();
        let session = SessionId::new();
        let root = BranchId::new();
        let mut timeline = SessionTimeline::from_config(TimelineConfig::Sqlite {
            database: db.0.clone(),
            session,
            root,
        })
        .unwrap();
        let (_, child, request) =
            crate::timeline::regenerate_owner_tests::admitted_recovery_source(&mut timeline);
        let selected = timeline.selection();
        let connection = Connection::open(&db.0).unwrap();
        let before = revision(&connection).unwrap();
        connection.exec("CREATE TRIGGER b65_dispatch_abort BEFORE INSERT ON timeline_events BEGIN SELECT RAISE(ABORT, 'b65 injection'); END").unwrap();
        assert!(matches!(
            timeline.permit_regenerate_dispatch(child, request, selected),
            Err(TimelineError::Storage(_))
        ));
        assert_eq!(timeline.store.branch(child).unwrap().head_sequence, 2);
        assert_eq!(revision(&connection).unwrap(), before);
        assert!(
            crate::timeline::domain::dispatch_may_have_started(
                &timeline.store.world(child).unwrap(),
                request.0
            )
            .unwrap()
            .is_none()
        );
        connection.exec("DROP TRIGGER b65_dispatch_abort").unwrap();
        let granted = timeline
            .permit_regenerate_dispatch(child, request, selected)
            .unwrap();
        assert_eq!(revision(&connection).unwrap(), before + 1);
        assert_eq!(timeline.store.branch(child).unwrap().head_sequence, 3);
        assert_eq!(
            timeline.permit_regenerate_dispatch(child, request, selected),
            Err(TimelineError::Conflict)
        );
        assert_eq!(
            timeline
                .reconcile_regenerate(child, request)
                .unwrap()
                .outcome,
            crate::timeline::RegenerateRecoveryOutcome::MayHaveDispatched(granted)
        );
    }

    #[test]
    fn abandoned_regenerate_sql_failure_rolls_back_receipt_and_revision() {
        use crate::timeline::{SessionTimeline, TimelineConfig};
        let db = TestDb::new();
        let session = SessionId::new();
        let root = BranchId::new();
        let mut timeline = SessionTimeline::from_config(TimelineConfig::Sqlite {
            database: db.0.clone(),
            session,
            root,
        })
        .unwrap();
        let (_, child, request) =
            crate::timeline::regenerate_owner_tests::admitted_recovery_source(&mut timeline);
        let selected = timeline.selection();
        let connection = Connection::open(&db.0).unwrap();
        let previous_revision = revision(&connection).unwrap();
        connection.exec("CREATE TRIGGER deny_b64_abandon BEFORE INSERT ON timeline_events WHEN NEW.branch_id IS NOT NULL BEGIN SELECT RAISE(ABORT, 'b64 injected abort'); END").unwrap();
        assert!(matches!(
            timeline.abandon_regenerate(child, request, selected),
            Err(TimelineError::Storage(_))
        ));
        assert_eq!(timeline.store.branch(child).unwrap().head_sequence, 2);
        assert_eq!(revision(&connection).unwrap(), previous_revision);
        assert!(
            crate::timeline::domain::abandoned_regenerate(
                &timeline.store.world(child).unwrap(),
                request.0
            )
            .unwrap()
            .is_none()
        );
        connection.exec("DROP TRIGGER deny_b64_abandon").unwrap();
        let accepted = timeline
            .abandon_regenerate(child, request, selected)
            .unwrap();
        assert_eq!(revision(&connection).unwrap(), previous_revision + 1);
        assert_eq!(
            timeline
                .reconcile_regenerate(child, request)
                .unwrap()
                .outcome,
            crate::timeline::RegenerateRecoveryOutcome::Abandoned(accepted)
        );
    }

    #[test]
    fn sqlite_failure_after_head_update_rolls_back_everything() {
        let db = TestDb::new();
        let mut repo = SqliteTimelineRepository::open(&db.0).unwrap();
        let branch = BranchId::new();
        repo.create_session(SessionId::new(), branch).unwrap();
        let conn = Connection::open(&db.0).unwrap();
        conn.exec("CREATE TRIGGER timeline_test_fail BEFORE INSERT ON timeline_events BEGIN SELECT RAISE(ABORT, 'injected failure'); END").unwrap();
        let draft = EventDraft::new(crate::timeline::domain::EventKind::UnityEvent);
        assert!(matches!(
            repo.append(branch, 0, "operation", json!({}), vec![draft.clone()]),
            Err(TimelineError::Storage(_))
        ));
        assert_eq!(repo.branch(branch).unwrap().head_sequence, 0);
        assert!(repo.world(branch).unwrap().is_empty());
        conn.exec("DROP TRIGGER timeline_test_fail").unwrap();
        assert!(
            repo.append(branch, 0, "operation", json!({}), vec![draft])
                .is_ok()
        );
        assert_eq!(repo.branch(branch).unwrap().head_sequence, 1);
    }
    #[test]
    fn guarded_append_is_atomic_with_external_selection_change() {
        let db = TestDb::new();
        let branch = BranchId::new();
        let mut first = SqliteTimelineRepository::open(&db.0).unwrap();
        first.create_session(SessionId::new(), branch).unwrap();
        let selection = first.select_branch(branch, None).unwrap();
        let mut other = SqliteTimelineRepository::open(&db.0).unwrap();
        let changed = other.select_branch(branch, Some(selection)).unwrap();
        let draft = EventDraft::new(EventKind::UnityEvent);
        assert_eq!(
            first.append_guarded(
                branch,
                0,
                "guarded:1",
                json!({}),
                vec![draft.clone()],
                AppendGuard {
                    selection_generation: selection.generation,
                    context: None,
                    accepted_reply_revision: None,
                },
            ),
            Err(TimelineError::ConcurrentWrite),
        );
        assert_eq!(first.branch(branch).unwrap().head_sequence, 0);
        assert!(
            first
                .append_guarded(
                    branch,
                    0,
                    "guarded:1",
                    json!({}),
                    vec![draft],
                    AppendGuard {
                        selection_generation: changed.generation,
                        context: None,
                        accepted_reply_revision: None,
                    },
                )
                .is_ok()
        );
        assert_eq!(first.branch(branch).unwrap().head_sequence, 1);
        assert_eq!(first.selection().unwrap(), Some(changed));
    }

    #[test]
    fn guarded_append_checks_reset_and_trigger_at_commit_time() {
        let db = TestDb::new();
        let branch = BranchId::new();
        let mut repo = SqliteTimelineRepository::open(&db.0).unwrap();
        repo.create_session(SessionId::new(), branch).unwrap();
        let selected = repo.select_branch(branch, None).unwrap();
        let mut source = EventDraft::new(EventKind::PlayerMessage);
        source.actor = Some("player".into());
        source.observers.insert(CharacterId::Crazy);
        let source_id = source.id;
        repo.append(branch, 0, "source", json!({}), vec![source])
            .unwrap();
        let guard = AppendGuard {
            selection_generation: selected.generation,
            context: Some((CharacterId::Crazy, 0, Some(source_id))),
            accepted_reply_revision: None,
        };
        let reply = || {
            let mut fact = EventDraft::new(EventKind::CharacterMessage);
            fact.actor = Some(CharacterId::Crazy.to_string());
            fact.observers.insert(CharacterId::Crazy);
            fact.links.push(crate::timeline::domain::CausalLink {
                relation: crate::timeline::domain::CausalRelation::ReplyTo,
                event_id: source_id,
            });
            fact
        };
        let mut reset = EventDraft::new(EventKind::CharacterContextReset);
        reset.observers.insert(CharacterId::Crazy);
        repo.append(branch, 1, "reset", json!({}), vec![reset])
            .unwrap();
        assert_eq!(repo.context_epoch(branch, CharacterId::Crazy), Ok(2));
        assert_eq!(
            repo.knows(branch, CharacterId::Crazy, source_id, Some(1)),
            Ok(true)
        );
        assert_eq!(
            repo.knows(branch, CharacterId::Crazy, source_id, None),
            Ok(false)
        );
        assert_eq!(
            repo.append_guarded(branch, 2, "reply", json!({}), vec![reply()], guard),
            Err(TimelineError::ConcurrentWrite),
        );
        assert_eq!(repo.branch(branch).unwrap().head_sequence, 2);
        let still_unknown = AppendGuard {
            context: Some((CharacterId::Crazy, 2, Some(source_id))),
            ..guard
        };
        assert_eq!(
            repo.append_guarded(branch, 2, "reply", json!({}), vec![reply()], still_unknown),
            Err(TimelineError::ConcurrentWrite),
        );
        assert_eq!(repo.branch(branch).unwrap().head_sequence, 2);
    }

    #[test]
    fn guarded_replay_never_bypasses_stale_selection() {
        let db = TestDb::new();
        let branch = BranchId::new();
        let mut repo = SqliteTimelineRepository::open(&db.0).unwrap();
        repo.create_session(SessionId::new(), branch).unwrap();
        let selection = repo.select_branch(branch, None).unwrap();
        let draft = EventDraft::new(EventKind::UnityEvent);
        let guard = AppendGuard {
            selection_generation: selection.generation,
            context: None,
            accepted_reply_revision: None,
        };
        let stored = repo
            .append_guarded(branch, 0, "receipt", json!({}), vec![draft.clone()], guard)
            .unwrap();
        let mut other = SqliteTimelineRepository::open(&db.0).unwrap();
        other.select_branch(branch, Some(selection)).unwrap();
        assert_eq!(
            repo.append_guarded(branch, 0, "receipt", json!({}), vec![draft], guard),
            Err(TimelineError::ConcurrentWrite),
        );
        assert_eq!(repo.world(branch).unwrap(), stored);
    }

    #[test]
    fn persisted_actor_identity_is_global_across_sessions() {
        let db = TestDb::new();
        let mut repo = SqliteTimelineRepository::open(&db.0).unwrap();
        let first = SessionId::new();
        repo.create_session(first, BranchId::new()).unwrap();
        let owners = repo.owners(first).unwrap();
        assert_eq!(
            owners.iter().filter(|owner| owner.is_primary()).count(),
            CharacterId::ALL.len()
        );
        let second = SessionId::new();
        repo.create_session(second, BranchId::new()).unwrap();
        let stolen = CharacterOwner::instance(
            ActorKey::new(second, owners[0].actor()),
            owners[0].template(),
        );
        assert_eq!(repo.bind_owner(stolen), Err(TimelineError::Conflict));
        drop(repo);
        let reopened = SqliteTimelineRepository::open(&db.0).unwrap();
        assert_eq!(reopened.owners(first).unwrap(), owners);
        assert_eq!(
            reopened.owners(second).unwrap().len(),
            CharacterId::ALL.len()
        );
    }

    #[test]
    fn sandbox_observations_are_private_atomic_and_replayable_after_restart() {
        let db = TestDb::new();
        let mut repo = SqliteTimelineRepository::open(&db.0).unwrap();
        let (session, branch) = repo.open_or_create_session().unwrap();
        repo.select_branch(branch, None).unwrap();
        let uuid = || Uuid::new_v4().simple().to_string();
        let cmd = "sandbox_observations";
        let packet = json!({
            "action":"timeline", "command":cmd, "protocol_version":1, "req_id":uuid(),
            "expected_branch_id":branch.0.simple().to_string(), "session_id":session.0.simple().to_string(),
            "operation_id":uuid(), "observer_character_id":"Kind", "events":[
                {"event_id":uuid(), "occurred_at_unix_ms":123, "text":"Door opened"},
                {"event_id":uuid(), "occurred_at_unix_ms":124, "text":"Door opened"}
            ]
        });
        let catalog = repo.unity_session_command("catalog", json!({})).unwrap();
        assert_eq!(catalog["sandbox_observations_version"], 1);
        let ack = repo.unity_session_command(cmd, packet.clone()).unwrap();
        assert_eq!(
            ack["event_ids"],
            json!([
                packet["events"][0]["event_id"],
                packet["events"][1]["event_id"]
            ])
        );
        assert_eq!(ack["branch_id"], packet["expected_branch_id"]);
        assert_eq!(ack["session_id"], packet["session_id"]);
        let facts = repo.world(branch).unwrap();
        assert_eq!(facts.len(), 2);
        assert!(
            facts
                .iter()
                .all(|fact| fact.draft.kind == EventKind::UnityEvent
                    && fact.draft.observers == [CharacterId::Kind].into()
                    && fact.draft.actor.is_none())
        );
        assert_eq!(facts[1].draft.occurred_at_unix_ms, 124);
        drop(repo);
        let mut repo = SqliteTimelineRepository::open(&db.0).unwrap();
        let mut retry = packet.clone();
        retry["req_id"] = json!(uuid());
        assert_eq!(repo.unity_session_command(cmd, retry).unwrap(), ack);
        for field in ["session_id", "expected_branch_id", "observer_character_id"] {
            let mut changed = packet.clone();
            changed[field] = if field == "observer_character_id" {
                json!("Crazy")
            } else {
                json!(uuid())
            };
            assert!(repo.unity_session_command(cmd, changed).is_err());
        }
        for (field, value) in [
            ("occurred_at_unix_ms", json!(0)),
            ("text", json!("different")),
            ("event_id", json!(uuid())),
        ] {
            let mut changed = packet.clone();
            changed["events"][1][field] = value;
            assert!(repo.unity_session_command(cmd, changed).is_err());
        }
        let mut partial = packet.clone();
        partial["operation_id"] = json!(uuid());
        partial["events"][0]["event_id"] = json!(uuid());
        assert!(repo.unity_session_command(cmd, partial).is_err());
        assert_eq!(repo.world(branch).unwrap(), facts);
        let transition = uuid();
        repo.unity_session_command("prepare",json!({
            "operation_id":transition,"kind":"new_session","expected_branch_id":branch.0,
            "snapshot":{"snapshot_id":uuid(),"version":1,"sha256":"a".repeat(64),"scene":"KindHouse"}
        })).unwrap();
        assert!(repo.unity_session_command(cmd, packet.clone()).is_err());
        for step in ["commit", "ack"] {
            repo.unity_session_command(step, json!({"operation_id":transition}))
                .unwrap();
        }
        assert!(repo.unity_session_command(cmd, packet).is_err());
    }

    #[test]
    fn unity_new_sandbox_story_copies_history_but_owns_its_session_and_requests() {
        let db = TestDb::new();
        let mut repo = SqliteTimelineRepository::open(&db.0).unwrap();
        let (source_session, source) = repo.open_or_create_session().unwrap();
        repo.select_branch(source, None).unwrap();
        let request = Uuid::new_v4();
        let mut input = EventDraft::new(EventKind::PlayerMessage);
        input.actor = Some("player".into());
        input.observers.insert(CharacterId::Kind);
        input
            .payload
            .insert("content".into(), json!("Remember this"));
        input.payload.insert("request_id".into(), json!(request));
        let mut reply = EventDraft::new(EventKind::CharacterMessage);
        reply.actor = Some("Kind".into());
        reply.observers.insert(CharacterId::Kind);
        reply
            .payload
            .insert("content".into(), json!([{"text":"I remember"}]));
        reply.payload.insert("request_id".into(), json!(request));
        reply.links.push(crate::timeline::domain::CausalLink {
            relation: crate::timeline::domain::CausalRelation::ReplyTo,
            event_id: input.id,
        });
        repo.append(source, 0, "turn", json!({}), vec![input, reply])
            .unwrap();
        let operation = Uuid::new_v4();
        let prepared = repo.unity_session_command("prepare", json!({
            "command":"prepare","operation_id":operation,"kind":"new_session",
            "expected_branch_id":source.0,"name":"Copied story",
            "snapshot":{"snapshot_id":Uuid::new_v4(),"version":1,"sha256":"a".repeat(64),"scene":"KindHouse"},
        })).unwrap();
        let root =
            BranchId(Uuid::parse_str(prepared["target_branch_id"].as_str().unwrap()).unwrap());
        let session =
            SessionId(Uuid::parse_str(prepared["target_session_id"].as_str().unwrap()).unwrap());
        let source_facts = repo.world(source).unwrap();
        assert_ne!(session, source_session);
        for command in ["commit", "ack"] {
            repo.unity_session_command(command, json!({"operation_id":operation}))
                .unwrap();
        }
        assert_eq!(repo.world(source).unwrap(), source_facts);
        assert!(repo.branch(root).unwrap().parent.is_none());
        let facts = repo.world(root).unwrap();
        assert_eq!(facts[0].draft.payload["content"], "Remember this");
        assert_eq!(
            facts[1].draft.payload["content"],
            json!([{"text":"I remember"}])
        );
        assert_ne!(facts[0].draft.payload["request_id"], json!(request));
        assert_eq!(
            facts[0].draft.payload["request_id"],
            facts[1].draft.payload["request_id"]
        );
        assert_eq!(
            facts[1].draft.payload["diagnostic_request_id"],
            json!(request)
        );
        assert_eq!(repo.owners(session).unwrap().len(), CharacterId::ALL.len());
        assert_eq!(repo.selection().unwrap().unwrap().branch_id, root);
        drop(repo);
        let repo = SqliteTimelineRepository::open(&db.0).unwrap();
        assert_eq!(repo.world(root).unwrap(), facts);
    }

    #[test]
    fn unity_retry_claim_rechecks_owner_selection_epoch_and_head_under_writer_lock() {
        use crate::timeline::{ContextAnchor, TimelineTurn};
        let db = TestDb::new();
        let mut repo = SqliteTimelineRepository::open(&db.0).unwrap();
        let (session, branch) = repo.open_or_create_session().unwrap();
        let selection = repo.select_branch(branch, None).unwrap();
        let character = CharacterId::Kind;
        let owner = repo.ensure_primary_owner(session, character).unwrap().key();
        let other = repo
            .ensure_primary_owner(session, CharacterId::Crazy)
            .unwrap()
            .key();
        let turn = TimelineTurn {
            selection,
            character,
            owner,
            context_epoch: 0,
            context_head: 0,
            trigger: None,
        };
        let request = Uuid::new_v4();
        let failed = Uuid::new_v4();
        let attempt = Uuid::new_v4();
        let terminal = json!({"status":"FAILED_ON_GENERATION","uid":failed});
        repo.unity_player_task(request, character, selection, 0, "wire")
            .unwrap();
        repo.finish_unity_player_task(request, &terminal).unwrap();
        let at = ContextAnchor {
            branch_id: branch.0,
            through: 0,
        };
        let mut stale = turn;
        stale.selection.generation += 1;
        for invalid in [
            stale,
            TimelineTurn {
                owner: other,
                ..turn
            },
            TimelineTurn {
                context_epoch: 1,
                ..turn
            },
        ] {
            assert!(
                repo.begin_unity_retry(request, failed, attempt, invalid, at)
                    .is_err()
            );
        }
        let mut second = SqliteTimelineRepository::open(&db.0).unwrap();
        let mut input = EventDraft::new(EventKind::PlayerMessage);
        input.actor = Some("player".into());
        input.observers.insert(character);
        input
            .payload
            .insert("content".into(), json!("Later message"));
        second
            .append(branch, 0, "later", json!({}), vec![input])
            .unwrap();
        assert!(
            repo.begin_unity_retry(request, failed, attempt, turn, at)
                .is_err()
        );
        assert!(repo.interrupted_unity_retries().unwrap().is_empty());
        assert_eq!(
            repo.unity_player_task(request, character, selection, 0, "wire")
                .unwrap(),
            Some(terminal)
        );
    }

    #[test]
    fn unity_player_delivery_receipts_survive_restart_and_reject_stale_scope() {
        let db = TestDb::new();
        let mut repo = SqliteTimelineRepository::open(&db.0).unwrap();
        let (_, branch) = repo.open_or_create_session().unwrap();
        let selection = repo.select_branch(branch, None).unwrap();
        let request = Uuid::new_v4();
        assert_eq!(
            repo.unity_player_task(request, CharacterId::Kind, selection, 0, "fingerprint")
                .unwrap(),
            None
        );
        assert!(
            repo.unity_player_task(request, CharacterId::Kind, selection, 0, "different")
                .is_err()
        );
        let terminal = json!({"type":"task_update", "status":"SUCCESS"});
        repo.finish_unity_player_task(request, &terminal).unwrap();
        drop(repo);
        let mut repo = SqliteTimelineRepository::open(&db.0).unwrap();
        assert_eq!(
            repo.unity_player_task(request, CharacterId::Kind, selection, 0, "fingerprint")
                .unwrap(),
            Some(terminal)
        );
        let mut reset = EventDraft::new(EventKind::CharacterContextReset);
        reset.observers.insert(CharacterId::Kind);
        repo.append(branch, 0, "reset", json!({}), vec![reset])
            .unwrap();
        assert!(
            repo.unity_player_task(request, CharacterId::Kind, selection, 0, "fingerprint")
                .is_err()
        );
        let epoch = repo.context_epoch(branch, CharacterId::Kind).unwrap();
        assert!(
            repo.unity_player_task(request, CharacterId::Kind, selection, epoch, "fingerprint")
                .is_err()
        );
    }

    #[test]
    fn hardcore_run_end_and_actor_epoch_are_isolated_from_sandbox_selection() {
        use crate::identity::HardcoreTurnScope;
        let db = TestDb::new();
        let mut repo = SqliteTimelineRepository::open(&db.0).unwrap();
        let (sandbox_session, sandbox) = repo.open_or_create_session().unwrap();
        repo.select_branch(sandbox, None).unwrap();

        let snapshot = |sha: &str| {
            json!({
                "version":1,"snapshot_id":Uuid::new_v4(),"sha256":sha.repeat(64),"scene":"KindHouse"
            })
        };
        let operation = Uuid::new_v4();
        let prepared = repo.unity_session_command("prepare", json!({
            "command":"prepare","operation_id":operation,"kind":"hardcore_new",
            "expected_branch_id":sandbox.0,"snapshot":snapshot("a"),"initial_world":snapshot("b"),
        })).unwrap();
        let ironman =
            BranchId(Uuid::parse_str(prepared["target_branch_id"].as_str().unwrap()).unwrap());
        let session =
            SessionId(Uuid::parse_str(prepared["target_session_id"].as_str().unwrap()).unwrap());
        assert_ne!(session, sandbox_session);
        assert!(repo.unity_gameplay_ready().is_err());
        let committed = repo
            .unity_session_command("commit", json!({"operation_id":operation}))
            .unwrap();
        repo.unity_session_command("ack", json!({"operation_id":operation}))
            .unwrap();
        assert_eq!(repo.selection().unwrap().unwrap().branch_id, ironman);
        assert_eq!(repo.owners(session).unwrap().len(), CharacterId::ALL.len());
        let checkpoint = committed["target"]["snapshot"].clone();

        let mut scope = HardcoreTurnScope {
            session_id: session,
            branch_id: ironman,
            actor_instance_id: "kind_actor".into(),
            character_id: CharacterId::Kind,
            epoch: 0,
        };
        let request = json!({
            "session_id":session.0,"expected_branch_id":ironman.0,
            "actor_id":"kind_actor","template_id":"Kind",
        });
        assert!(
            repo.unity_admit_game_scope(
                CharacterId::Kind,
                Some(&scope),
                repo.selection().unwrap().unwrap()
            )
            .is_err()
        );
        repo.unity_session_command("hardcore_actor_bind", request.clone())
            .unwrap();
        assert!(
            repo.unity_admit_game_scope(
                CharacterId::Kind,
                None,
                repo.selection().unwrap().unwrap()
            )
            .is_err()
        );
        assert!(
            repo.unity_admit_game_scope(
                CharacterId::Kind,
                Some(&scope),
                repo.selection().unwrap().unwrap()
            )
            .is_ok()
        );
        let mut wrong = request.clone();
        wrong["template_id"] = json!("Cappie");
        assert!(
            repo.unity_session_command("hardcore_actor_bind", wrong)
                .is_err()
        );
        let mut death = request;
        death["operation_id"] = json!(Uuid::new_v4());
        let receipt = repo
            .unity_session_command("hardcore_actor_death", death.clone())
            .unwrap();
        assert_eq!(receipt["epoch"], 1);
        assert!(
            repo.unity_admit_game_scope(
                CharacterId::Kind,
                Some(&scope),
                repo.selection().unwrap().unwrap()
            )
            .is_err()
        );
        scope.epoch = 1;
        assert!(
            repo.unity_admit_game_scope(
                CharacterId::Kind,
                Some(&scope),
                repo.selection().unwrap().unwrap()
            )
            .is_ok()
        );
        drop(repo);
        let mut repo = SqliteTimelineRepository::open(&db.0).unwrap();
        assert_eq!(
            repo.unity_session_command("hardcore_actor_death", death)
                .unwrap(),
            receipt
        );

        let before_resume = repo.world(ironman).unwrap();
        let resume = Uuid::new_v4();
        repo.unity_session_command("reconnect", json!({
            "command":"reconnect","operation_id":resume,"kind":"resume", "expected_branch_id":ironman.0,
            "snapshot":checkpoint.clone(),
        })).unwrap();
        for command in ["commit", "ack"] {
            repo.unity_session_command(command, json!({"operation_id":resume}))
                .unwrap();
        }
        assert_eq!(repo.world(ironman).unwrap(), before_resume);
        assert!(repo.unity_sandbox_write().is_err());

        let back = Uuid::new_v4();
        repo.unity_session_command(
            "prepare",
            json!({
                "command":"prepare","operation_id":back,"kind":"select_branch",
                "expected_branch_id":ironman.0,"snapshot":snapshot("c"),
                "target_branch_id":sandbox.0,"expected_target_session_id":sandbox_session.0,
            }),
        )
        .unwrap();
        for command in ["commit", "ack"] {
            repo.unity_session_command(command, json!({"operation_id":back}))
                .unwrap();
        }
        let sandbox_facts = repo.world(sandbox).unwrap();
        let ironman_facts = repo.world(ironman).unwrap();
        let end_id = Uuid::new_v4().simple().to_string();
        let ended =
            json!({"session_id":session.0,"expected_branch_id":ironman.0,"operation_id":end_id});
        let end_receipt = repo
            .unity_session_command("hardcore_end", ended.clone())
            .unwrap();
        assert_eq!(
            repo.unity_session_command("hardcore_end", ended).unwrap(),
            end_receipt
        );
        assert_eq!(repo.world(sandbox).unwrap(), sandbox_facts);
        assert_eq!(repo.world(ironman).unwrap(), ironman_facts);
        assert_eq!(repo.selection().unwrap().unwrap().branch_id, sandbox);
        assert!(
            repo.unity_admit_game_scope(
                CharacterId::Kind,
                None,
                repo.selection().unwrap().unwrap()
            )
            .is_ok()
        );
        assert!(
            repo.unity_admit_game_scope(
                CharacterId::Kind,
                Some(&scope),
                repo.selection().unwrap().unwrap()
            )
            .is_err()
        );
        assert!(repo.unity_session_command("prepare", json!({
            "command":"prepare","operation_id":Uuid::new_v4(),"kind":"resume",
            "expected_branch_id":sandbox.0,"target_branch_id":ironman.0,"snapshot":checkpoint,
        })).is_err());
    }

    #[test]
    fn unity_fork_recovers_across_restarts_without_discarding_the_parent_future() {
        let db = TestDb::new();
        let mut repo = SqliteTimelineRepository::open(&db.0).unwrap();
        let (session, root) = repo.open_or_create_session().unwrap();
        repo.select_branch(root, None).unwrap();
        let first = Uuid::new_v4();
        let snapshot = |label: &str| {
            json!({
                "version": 1, "snapshot_id": Uuid::new_v4(), "sha256": "a".repeat(64), "scene": label,
            })
        };
        let sandbox = snapshot("KindHouse");
        let checkpoint = repo
            .unity_session_command(
                "prepare",
                json!({
                    "command":"prepare", "operation_id":first, "kind":"checkpoint",
                    "expected_branch_id":root.0, "snapshot":sandbox,
                }),
            )
            .unwrap();
        for command in ["commit", "ack"] {
            repo.unity_session_command(command, json!({"operation_id":first}))
                .unwrap();
        }
        let later = EventDraft::new(EventKind::UnityEvent);
        let later_id = later.id;
        let head = repo.branch(root).unwrap().head_sequence;
        repo.append(root, head, "future", json!({}), vec![later])
            .unwrap();

        let fork = Uuid::new_v4();
        let intent = json!({
            "command":"prepare", "operation_id":fork, "kind":"fork",
            "expected_branch_id":root.0, "snapshot":snapshot("KindHouse"),
            "checkpoint_id":checkpoint["target"]["checkpoint_id"],
        });
        let prepared = repo
            .unity_session_command("prepare", intent.clone())
            .unwrap();
        let child =
            BranchId(Uuid::parse_str(prepared["target_branch_id"].as_str().unwrap()).unwrap());
        assert_eq!(repo.branch(root).unwrap().head_sequence, head + 2);
        assert!(repo.unity_gameplay_ready().is_err());
        drop(repo);

        let mut repo = SqliteTimelineRepository::open(&db.0).unwrap();
        assert_eq!(
            repo.unity_session_command("prepare", intent).unwrap(),
            prepared
        );
        let committed = repo
            .unity_session_command("commit", json!({"operation_id":fork}))
            .unwrap();
        assert_eq!(committed["state"], "committed");
        assert_eq!(repo.selection().unwrap().unwrap().branch_id, child);
        assert!(repo.event(child, later_id).is_err());
        assert!(repo.event(root, later_id).is_ok());
        assert!(repo.unity_gameplay_ready().is_err());
        let child_head = repo.branch(child).unwrap().head_sequence;
        drop(repo);

        let mut repo = SqliteTimelineRepository::open(&db.0).unwrap();
        assert_eq!(
            repo.unity_session_command("status", json!({"operation_id":fork}))
                .unwrap(),
            committed
        );
        assert_eq!(
            repo.unity_session_command("commit", json!({"operation_id":fork}))
                .unwrap(),
            committed
        );
        assert_eq!(repo.branch(child).unwrap().head_sequence, child_head);
        repo.unity_session_command("ack", json!({"operation_id":fork}))
            .unwrap();
        assert!(repo.unity_gameplay_ready().is_ok());

        let select = Uuid::new_v4();
        let parent_head = repo.branch(root).unwrap().head_sequence;
        let selecting = repo
            .unity_session_command(
                "prepare",
                json!({
                    "command":"prepare", "operation_id":select, "kind":"select_branch",
                    "expected_branch_id":child.0, "target_branch_id":root.0,
                    "expected_target_session_id":session.0, "snapshot":snapshot("KindHouse"),
                }),
            )
            .unwrap();
        assert_eq!(selecting["unity_world"], "preserve");
        for command in ["commit", "ack"] {
            repo.unity_session_command(command, json!({"operation_id":select}))
                .unwrap();
        }
        assert_eq!(repo.selection().unwrap().unwrap().branch_id, root);
        assert_eq!(repo.branch(root).unwrap().head_sequence, parent_head);
        assert!(repo.event(root, later_id).is_ok());
    }

    #[test]
    fn opening_pre_actor_database_preserves_facts_and_assigns_stable_primary_actors() {
        let db = TestDb::new();
        let mut repo = SqliteTimelineRepository::open(&db.0).unwrap();
        let (session, root) = repo.open_or_create_session().unwrap();
        assert_eq!(repo.owners(session).unwrap().len(), CharacterId::ALL.len());
        let selection = repo.select_branch(root, None).unwrap();
        let facts = repo
            .append(
                root,
                0,
                "legacy",
                json!({}),
                vec![EventDraft::new(EventKind::UnityEvent)],
            )
            .unwrap();
        let previous_revision = revision(&Connection::open(&db.0).unwrap()).unwrap();
        drop(repo);
        Connection::open(&db.0)
            .unwrap()
            .exec(
                "BEGIN; DROP TABLE timeline_actors; UPDATE timeline_schema SET version=2; COMMIT;",
            )
            .unwrap();

        let repo = SqliteTimelineRepository::open(&db.0).unwrap();
        assert_eq!(repo.world(root).unwrap(), facts);
        assert_eq!(repo.selection().unwrap(), Some(selection));
        assert_eq!(
            revision(&Connection::open(&db.0).unwrap()).unwrap(),
            previous_revision
        );
        let owners = repo.owners(session).unwrap();
        assert_eq!(owners.len(), CharacterId::ALL.len());
        assert!(owners.iter().all(|owner| owner.is_primary()));
        drop(repo);

        let reopened = SqliteTimelineRepository::open(&db.0).unwrap();
        assert_eq!(reopened.owners(session).unwrap(), owners);
    }

    #[test]
    fn version_three_adds_twod_without_changing_existing_actors_or_facts() {
        let db = TestDb::new();
        let mut repo = SqliteTimelineRepository::open(&db.0).unwrap();
        let (session, root) = repo.open_or_create_session().unwrap();
        let selection = repo.select_branch(root, None).unwrap();
        let facts = repo
            .append(
                root,
                0,
                "legacy",
                json!({}),
                vec![EventDraft::new(EventKind::UnityEvent)],
            )
            .unwrap();
        let existing: Vec<_> = repo
            .owners(session)
            .unwrap()
            .into_iter()
            .filter(|owner| owner.template() != CharacterId::TwoD)
            .collect();
        let previous_revision = revision(&Connection::open(&db.0).unwrap()).unwrap();
        drop(repo);
        Connection::open(&db.0).unwrap().exec(
            "BEGIN; DELETE FROM timeline_actors WHERE template='TwoD'; UPDATE timeline_schema SET version=3; COMMIT;",
        ).unwrap();

        let repo = SqliteTimelineRepository::open(&db.0).unwrap();
        let owners = repo.owners(session).unwrap();
        assert_eq!(owners.len(), CharacterId::ALL.len());
        assert!(existing.iter().all(|owner| owners.contains(owner)));
        assert!(
            owners
                .iter()
                .any(|owner| owner.template() == CharacterId::TwoD && owner.is_primary())
        );
        assert_eq!(repo.world(root).unwrap(), facts);
        assert_eq!(repo.selection().unwrap(), Some(selection));
        assert_eq!(
            revision(&Connection::open(&db.0).unwrap()).unwrap(),
            previous_revision
        );
        drop(repo);
        assert_eq!(
            SqliteTimelineRepository::open(&db.0)
                .unwrap()
                .owners(session)
                .unwrap(),
            owners
        );
    }

    #[test]
    fn reopening_a_session_without_primary_actors_is_rejected() {
        use crate::timeline::{SessionTimeline, TimelineConfig};
        let db = TestDb::new();
        let session = SessionId::new();
        let root = BranchId::new();
        SqliteTimelineRepository::open(&db.0)
            .unwrap()
            .create_session(session, root)
            .unwrap();
        Connection::open(&db.0)
            .unwrap()
            .write(
                "DELETE FROM timeline_actors WHERE session_id=? AND role='primary'",
                &[&session.0.to_string()],
            )
            .unwrap();
        assert!(matches!(
            SessionTimeline::from_config(TimelineConfig::Sqlite {
                database: db.0.clone(),
                session,
                root,
            }),
            Err(TimelineError::Storage(_))
        ));
    }
}

#[cfg(all(test, feature = "sqlite-system"))]
mod historical_input_fork_tests {
    use super::*;
    use crate::timeline::conversation::{ConversationMessage, ConversationSpeaker};
    use serde_json::json;

    #[test]
    fn historical_input_sqlite_transaction_rolls_back_and_rejects_two_writers() {
        let db = std::env::temp_dir().join(format!("neuromita-b59-sql-{}.db", Uuid::new_v4()));
        let parent = BranchId::new();
        let mut repo = SqliteTimelineRepository::open(&db).unwrap();
        repo.create_session(SessionId::new(), parent).unwrap();
        let selection = repo.select_branch(parent, None).unwrap();
        let message = ConversationMessage::new(
            "source",
            ConversationSpeaker::Player,
            json!("image and text"),
            [CharacterId::Crazy],
        );
        let input = message.id;
        repo.append(
            parent,
            0,
            "source",
            json!({}),
            vec![message.into_draft().unwrap()],
        )
        .unwrap();
        let before = revision(&Connection::open(&db).unwrap()).unwrap();
        Connection::open(&db).unwrap().exec("CREATE TRIGGER fail_selection BEFORE UPDATE ON timeline_active_selection BEGIN SELECT RAISE(ABORT, 'fail'); END").unwrap();
        let failed = BranchId::new();
        assert!(matches!(
            repo.fork_and_select_player_input(
                parent,
                1,
                input,
                CharacterId::Crazy,
                failed,
                selection
            ),
            Err(TimelineError::Storage(_))
        ));
        assert_eq!(repo.branch(failed), Err(TimelineError::NotFound));
        assert_eq!(repo.selection().unwrap(), Some(selection));
        assert_eq!(revision(&Connection::open(&db).unwrap()).unwrap(), before);
        Connection::open(&db)
            .unwrap()
            .exec("DROP TRIGGER fail_selection")
            .unwrap();
        let winner = BranchId::new();
        let loser = BranchId::new();
        let mut second_writer = SqliteTimelineRepository::open(&db).unwrap();
        let committed = repo
            .fork_and_select_player_input(parent, 1, input, CharacterId::Crazy, winner, selection)
            .unwrap();
        assert_eq!(
            second_writer.fork_and_select_player_input(
                parent,
                1,
                input,
                CharacterId::Crazy,
                loser,
                selection
            ),
            Err(TimelineError::ConcurrentWrite)
        );
        assert_eq!(repo.branch(loser), Err(TimelineError::NotFound));
        assert_eq!(repo.selection().unwrap(), Some(committed));
        assert_eq!(repo.event(winner, input).unwrap().draft.id, input);
        drop((repo, second_writer));
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{}", db.display(), suffix));
        }
    }
}
