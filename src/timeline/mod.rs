use std::{cell::RefCell, collections::HashMap, sync::Arc};

use tokio::sync::watch;

use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::{
    identity::{CharacterId, RequestId},
    interaction::TurnIntent,
};

pub use crate::identity::EventId;
#[cfg(test)]
mod context_read_tests;
mod context_summary;
pub(crate) use context_summary::CharacterConversationView;
pub(crate) mod character_projection;
mod event_index;
pub(crate) mod memory_expiry;
mod message_history;
pub(crate) mod reminder;
mod reply_behavior;
pub use event_index::{EventSet, SharedEventMap};
pub use message_history::MessageHistory;
pub mod conversation;
pub mod domain;
pub mod file_attachments;
#[cfg(test)]
mod historical_input_fork_tests;
pub mod ingress;
#[cfg(test)]
mod knowledge_revision_tests;
mod legacy;
#[cfg(test)]
mod memory_maintenance_tests;
mod memory_operations;
mod portable_operations;
pub(crate) mod prefix;
#[cfg(test)]
mod regenerate_dispatch_tests;
#[cfg(test)]
mod regenerate_enumeration_tests;
#[cfg(test)]
mod regenerate_owner_tests;
mod regenerate_receipt;
mod variable_operations;
pub(crate) mod visual_assets;
pub(crate) use regenerate_receipt::SameBranchRegenerateReceipt;
use regenerate_receipt::SameBranchRegenerateRecoverySnapshot;
#[doc(hidden)]
pub use regenerate_receipt::{
    RegenerateAdmissionReceipt, RegenerateConfigurationReference, RegenerateRecoveryOutcome,
    RegenerateRecoverySnapshot,
};

pub use memory_purge::global::{GlobalAction, GlobalReview};
pub(crate) mod camera_observation;
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) mod memory_purge;
#[cfg(test)]
mod memory_purge_tests;
pub mod message_actions;
mod relationship_access;
pub mod selection;
mod session_command;
pub(crate) use session_command::SessionCommand;
pub mod storage;
pub(crate) mod tv_observation;
pub mod view;

pub use context_summary::ContextReadVersion;
use context_summary::{ContextSummary, ContextSummaryCache};
use conversation::{ConversationAudience, ConversationMessage, ConversationSpeaker};
#[cfg(all(test, feature = "sqlite-system"))]
use domain::{CharacterBehavior, MemoryChange};
use legacy::{legacy_event, make_draft};
use message_actions::MessageAction;
use selection::{SessionWorkspace, TimelineAdmission, TimelineSelection, TimelineTurn};
use view::MitaView;
#[cfg(test)]
use view::TimelineMessageQueries;

#[cfg(feature = "sqlite-system")]
use selection::TimelineSelectionRepository;

use domain::{
    AppendGuard, AppliedEffect, BranchId, CausalLink, CausalRelation, CharacterMemories,
    CharacterWorkingState, EventDraft, EventKind, SessionId, TimelineRepository, TimelineStore,
};

/// Opaque, process-local read-only cursor. Its private fields bind the ordered
/// range to one session, character and persisted fact/selection snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct RegenerateAdmissionCursor {
    session: SessionId,
    character: CharacterId,
    after: BranchId,
    revision: Option<u64>,
    selection: TimelineSelection,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct RegenerateAdmissionPage {
    pub entries: Vec<RegenerateRecoverySnapshot>,
    pub next: Option<RegenerateAdmissionCursor>,
}

/// Canonical proof supplied by the read-only Regenerate preview. The owner must
/// revalidate every field against its selected Timeline before forking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RegenerateSource {
    pub character: CharacterId,
    pub accepted_message: EventId,
    pub accepted_request: RequestId,
    pub original_input: EventId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RegenerateKnowledgePlan {
    pub source: RegenerateSource,
    pub selection: TimelineSelection,
    pub head: u64,
    /// Only authored messages of the selected character, never another Mita.
    pub hide_messages: Vec<EventId>,
    /// Facts this character currently knows that are selected for revocation.
    pub forget_events: Vec<EventId>,
    /// Effects requiring separate reconciliation: knowledge mutation does not undo them.
    pub related_effects: Vec<EventId>,
}

#[derive(Debug, Clone)]
pub(crate) struct AcceptedReplyEvents {
    pub message: EventId,
    pub game: Vec<EventId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextAnchor {
    pub branch_id: Uuid,
    pub through: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimelineFence {
    pub at: ContextAnchor,
    pub selection: TimelineSelection,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextPosition {
    Latest,
    At(ContextAnchor),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ContextCaptureError {
    #[error("generation context belongs to a prior character knowledge epoch")]
    StaleKnowledge,
    #[error("{0}")]
    Invalid(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventContent {
    PlayerMessage {
        text: Arc<str>,
    },
    Observation {
        text: Arc<str>,
    },
    Reaction {
        text: Arc<str>,
        target: EventId,
    },
    Initiation {
        text: Arc<str>,
    },
    CharacterReply {
        text: Arc<str>,
        reply_to: EventId,
        context: ContextAnchor,
    },
}

#[derive(Debug, Clone)]
pub struct TimelineEvent {
    pub id: EventId,
    pub sequence: u64,
    pub observer: CharacterId,
    pub request_id: Option<RequestId>,
    pub content: EventContent,
}

pub(crate) struct ReplyCommit {
    pub game: Option<crate::games::GameSlot>,
    pub expected_head: u64,
}

pub(crate) struct GeneratedReply {
    pub request: RequestId,
    pub intent: TurnIntent,
    pub turn: TimelineTurn,
    pub expected_revision: u64,
    pub content: serde_json::Value,
    pub audience: ConversationAudience,
    pub effects: Vec<AppliedEffect>,
}

pub(crate) struct TimelineContextSnapshot {
    pub(crate) read_version: ContextReadVersion,
    pub(crate) accepted_state_changes:
        std::sync::Arc<crate::timeline::character_projection::AcceptedStateChanges>,
    pub(crate) state: crate::character_state::CharacterState,
    pub(crate) variables: std::collections::BTreeMap<String, serde_json::Value>,
    pub(crate) working_state: CharacterWorkingState,
    pub(crate) memories: CharacterMemories,
    pub(crate) known: Vec<domain::KnownEvent>,
    pub(crate) game: crate::games::GameSlot,
    pub(crate) game_token: Option<EventId>,
    pub(crate) view: MitaView,
}

pub enum TimelineConfig {
    Transient,
    Persistent {
        database: std::path::PathBuf,
    },
    #[cfg(feature = "sqlite-system")]
    Sqlite {
        database: std::path::PathBuf,
        session: SessionId,
        root: BranchId,
    },
}

/// Provenance of the exact texts that are about to leave Core for a provider.
/// The persistent Timeline authorizes these against its live canonical projection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum KnowledgeDispatchSource {
    Memory(domain::MemoryId, String),
    History(EventId, String),
}

/// RAII token proving a pinned Timeline view cannot be invalidated by any
/// SQLite writer until the outgoing provider invocation finishes or is cancelled.
#[must_use]
pub(crate) struct KnowledgeDispatchLease {
    #[cfg(feature = "sqlite-system")]
    _sqlite: Option<storage::SqliteKnowledgeDispatchLease>,
}

impl KnowledgeDispatchLease {
    #[cfg(feature = "sqlite-system")]
    pub(crate) fn from_sqlite(lease: storage::SqliteKnowledgeDispatchLease) -> Self {
        Self {
            _sqlite: Some(lease),
        }
    }
    #[cfg(test)]
    pub(crate) fn transient_for_test() -> Self {
        Self {
            #[cfg(feature = "sqlite-system")]
            _sqlite: None,
        }
    }
}

/// One atomic read of an exact actor. The private fence travels with the
/// snapshot so two siblings at the same head and epoch are not interchangeable.
#[cfg(feature = "sqlite-system")]
pub struct HardcoreActorSnapshot {
    scope: crate::identity::HardcoreTurnScope,
    selection: TimelineSelection,
    head: u64,
    owner: domain::CharacterOwner,
    known: Vec<domain::KnownEvent>,
    memories: CharacterMemories,
}

#[cfg(feature = "sqlite-system")]
impl HardcoreActorSnapshot {
    pub fn owner(&self) -> domain::CharacterOwner {
        self.owner
    }
    pub fn known(&self) -> &[domain::KnownEvent] {
        &self.known
    }
    pub fn memories(&self) -> &CharacterMemories {
        &self.memories
    }
    pub fn scope(&self) -> &crate::identity::HardcoreTurnScope {
        &self.scope
    }
}

pub(crate) struct SessionTimeline {
    session: SessionId,
    branch: BranchId,
    store: Box<dyn TimelineRepository + Send>,
    workspace: SessionWorkspace,
    selection_updates: watch::Sender<TimelineSelection>,
    commit_updates: watch::Sender<()>,
    context_updates: HashMap<CharacterId, watch::Sender<u64>>,
    memory_updates: HashMap<CharacterId, watch::Sender<u64>>,
    context_summaries: RefCell<ContextSummaryCache>,
    #[cfg(feature = "sqlite-system")]
    selection_repository: Option<storage::SqliteTimelineRepository>,
}

#[cfg(feature = "sqlite-system")]
pub(crate) struct PersistentTimelineObservation {
    pub(crate) selection: TimelineSelection,
    pub(crate) revision: u64,
    pub(crate) epochs: HashMap<CharacterId, u64>,
}

impl SessionTimeline {
    #[cfg(feature = "sqlite-system")]
    pub(crate) fn dispatch_repository(&self) -> Option<storage::SqliteTimelineRepository> {
        self.selection_repository.clone()
    }

    #[cfg(all(test, feature = "sqlite-system"))]
    pub(crate) fn unity_session_command(
        &mut self,
        command: &str,
        intent: serde_json::Value,
    ) -> Result<serde_json::Value, domain::TimelineError> {
        self.apply_session(SessionCommand::decode(command, intent)?)
    }

    pub(crate) fn apply_session(
        &mut self,
        command: SessionCommand,
    ) -> Result<serde_json::Value, domain::TimelineError> {
        #[cfg(feature = "sqlite-system")]
        if let Some(repository) = &mut self.selection_repository {
            let refresh = command.refreshes_timeline();
            let reset_character = command.reset_character();
            let response = repository.apply_session(command)?;
            if refresh {
                self.refresh_persistent_timeline(None)?;
            }
            if let Some(character) = reset_character {
                self.notify_memory_changed(character);
            }
            return Ok(response);
        }
        let _ = command;
        Err(domain::TimelineError::Invalid(
            "Unity joint sessions require persistent Timeline storage",
        ))
    }

    pub(crate) fn cartridge_histories(
        &self,
        selection: TimelineSelection,
    ) -> Result<serde_json::Value, domain::TimelineError> {
        self.assert_selection(selection)?;
        self.assert_sandbox_write()?;
        #[cfg(feature = "sqlite-system")]
        if let Some(repository) = &self.selection_repository {
            return repository.cartridge_histories(selection);
        }
        Ok(serde_json::json!({}))
    }

    pub(crate) fn commit_cartridge(
        &self,
        selection: TimelineSelection,
        character: &str,
        previous: &serde_json::Value,
        next: &serde_json::Value,
    ) -> Result<(), domain::TimelineError> {
        self.assert_selection(selection)?;
        self.assert_sandbox_write()?;
        #[cfg(feature = "sqlite-system")]
        if let Some(repository) = &self.selection_repository {
            return repository.commit_cartridge(selection, character, previous, next);
        }
        let _ = (character, previous, next);
        Ok(())
    }

    /// Receipt state is transport metadata. Canonical input and accepted replies
    /// remain the source of truth if a process stops between commit and delivery.
    pub(crate) fn unity_player_task(
        &self,
        request: crate::identity::RequestId,
        character: CharacterId,
        fingerprint: &str,
    ) -> Result<Option<serde_json::Value>, domain::TimelineError> {
        let admission = self.admission(character, self.selection())?;
        self.assert_game_scope(character, None)?;
        #[cfg(feature = "sqlite-system")]
        if let Some(repository) = &self.selection_repository {
            return repository.unity_player_task(
                request.0,
                character,
                admission.selection,
                admission.context_epoch,
                fingerprint,
            );
        }
        let _ = (request, fingerprint, admission);
        Ok(None)
    }

    /// Read-only reconnect proof. Unknown requests must never reserve a player task.
    pub(crate) fn stored_unity_failure(
        &self,
        request: uuid::Uuid,
        turn: TimelineTurn,
        fingerprint: &str,
    ) -> Result<serde_json::Value, domain::TimelineError> {
        self.assert_sandbox_write()?;
        self.assert_turn(turn)?;
        #[cfg(feature = "sqlite-system")]
        if let Some(repository) = &self.selection_repository {
            return repository.stored_unity_failure(request, turn, fingerprint);
        }
        let _ = (request, fingerprint);
        Err(domain::TimelineError::NotFound)
    }

    /// First contact can populate the actor's memories between input admission
    /// and provider failure. No later dialogue or world event may be skipped.
    pub(crate) fn unity_retry_anchor(
        &self,
        character: CharacterId,
        request: crate::identity::RequestId,
    ) -> Result<ContextAnchor, domain::TimelineError> {
        let at = self.anchor();
        let domain::RequestEvidence::PlayerInput(fact) =
            self.request_evidence_at(character, request, at)?
        else {
            return Err(domain::TimelineError::Conflict);
        };
        if fact.draft.id.0 != request.0 {
            return Err(domain::TimelineError::Conflict);
        }
        if fact.sequence == at.through {
            return Ok(at);
        }
        #[cfg(feature = "sqlite-system")]
        if let Some(repository) = &self.selection_repository {
            return if repository.only_actor_memory_since(self.branch, character, fact.sequence)? {
                Ok(at)
            } else {
                Err(domain::TimelineError::Conflict)
            };
        }
        let actor = character.to_string();
        if self
            .store
            .world(self.branch)?
            .iter()
            .filter(|row| row.sequence > fact.sequence)
            .all(|row| {
                row.draft.kind == domain::EventKind::CharacterMemoryChanged
                    && row.draft.actor.as_deref() == Some(actor.as_str())
                    && matches!(
                        row.draft
                            .payload
                            .get("change")
                            .and_then(|change| change["operation"].as_str()),
                        Some("upsert" | "upsert_relation")
                    )
            })
        {
            Ok(at)
        } else {
            Err(domain::TimelineError::Conflict)
        }
    }

    pub(crate) fn begin_unity_retry(
        &self,
        request: uuid::Uuid,
        previous: uuid::Uuid,
        attempt: uuid::Uuid,
        turn: TimelineTurn,
        at: ContextAnchor,
    ) -> Result<(), domain::TimelineError> {
        self.assert_sandbox_write()?;
        self.assert_turn(turn)?;
        if self.unity_retry_anchor(turn.character, crate::identity::RequestId(request))? != at {
            return Err(domain::TimelineError::Conflict);
        }
        #[cfg(feature = "sqlite-system")]
        if let Some(repository) = &self.selection_repository {
            return repository.begin_unity_retry(request, previous, attempt, turn, at);
        }
        let _ = (request, previous, attempt);
        Ok(())
    }

    pub(crate) fn pending_unity_player_replies(
        &self,
    ) -> Result<Vec<(uuid::Uuid, CharacterId, domain::TimelineFact)>, domain::TimelineError> {
        #[cfg(feature = "sqlite-system")]
        if let Some(repository) = &self.selection_repository {
            return repository.pending_unity_player_replies();
        }
        Ok(Vec::new())
    }

    pub(crate) fn interrupted_unity_retries(
        &self,
    ) -> Result<Vec<(uuid::Uuid, CharacterId, uuid::Uuid)>, domain::TimelineError> {
        #[cfg(feature = "sqlite-system")]
        if let Some(repository) = &self.selection_repository {
            return repository.interrupted_unity_retries();
        }
        Ok(Vec::new())
    }

    pub(crate) fn finish_unity_player_task(
        &self,
        request: crate::identity::RequestId,
        terminal: &serde_json::Value,
    ) -> Result<(), domain::TimelineError> {
        #[cfg(feature = "sqlite-system")]
        if let Some(repository) = &self.selection_repository {
            return repository.finish_unity_player_task(request.0, terminal);
        }
        let _ = (request, terminal);
        Ok(())
    }

    pub(crate) fn for_game_scope(
        &self,
        character: CharacterId,
        scope: Option<&crate::identity::HardcoreTurnScope>,
    ) -> Result<Option<(domain::CharacterOwner, SessionTimeline)>, domain::TimelineError> {
        if self.store.instance_binding().is_some() {
            return Err(domain::TimelineError::Conflict);
        }
        #[cfg(feature = "sqlite-system")]
        if let Some(repository) = &self.selection_repository {
            let selection = self.selection();
            let Some((owner, store)) =
                repository.private_actor_repository(character, scope, self.session, selection)?
            else {
                return Ok(None);
            };
            let context_epoch = store.context_epoch(selection.branch_id, character)?;
            let context_updates = CharacterId::ALL
                .into_iter()
                .map(|id| {
                    let epoch = if id == character { context_epoch } else { 0 };
                    (id, watch::channel(epoch).0)
                })
                .collect();
            return Ok(Some((
                owner,
                Self {
                    session: self.session,
                    branch: selection.branch_id,
                    store,
                    workspace: SessionWorkspace::from_selection(selection),
                    selection_updates: self.selection_updates.clone(),
                    commit_updates: self.commit_updates.clone(),
                    context_updates,
                    memory_updates: Self::memory_channels(),
                    context_summaries: RefCell::new(ContextSummaryCache::default()),
                    // The indexed SQLite shortcuts address the primary template only.
                    selection_repository: None,
                },
            )));
        }
        self.assert_game_scope(character, scope)?;
        Ok(None)
    }

    pub(crate) fn assert_game_scope(
        &self,
        character: CharacterId,
        scope: Option<&crate::identity::HardcoreTurnScope>,
    ) -> Result<(), domain::TimelineError> {
        #[cfg(feature = "sqlite-system")]
        if let Some(repository) = &self.selection_repository {
            let owner = repository.unity_admit_game_scope(character, scope, self.selection())?;
            // This entry point feeds the template-only CharacterHandler. A second
            // actor must use its own exact snapshot, never the primary context.
            if owner.is_some_and(|owner| !owner.is_primary()) {
                return Err(domain::TimelineError::Invalid(
                    "an instance-bound Timeline is required for this actor",
                ));
            }
            return Ok(());
        }
        if let Some((owner, actor, epoch)) = self.store.instance_binding() {
            let scope = scope.ok_or(domain::TimelineError::Conflict)?;
            if scope.session_id != self.session
                || scope.branch_id != self.branch
                || character != owner.template()
                || scope.character_id != character
                || scope.actor_instance_id != actor
                || scope.epoch != epoch
            {
                return Err(domain::TimelineError::Conflict);
            }
            return self.assert_gameplay_ready();
        }
        if scope.is_some() {
            return Err(domain::TimelineError::Invalid(
                "exact game turns require persistent storage",
            ));
        }
        Ok(())
    }

    pub(crate) fn record_unity_action_receipt(
        &mut self,
        character: CharacterId,
        request: crate::identity::RequestId,
        receipt: serde_json::Value,
    ) -> Result<bool, domain::TimelineError> {
        self.assert_sandbox_write()?;
        let at = self.anchor();
        let reply = self
            .accepted_reply_at(character, request, at)?
            .ok_or(domain::TimelineError::NotFound)?;
        self.reaction_cause_at(character, TurnIntent::Reply(reply.draft.id), at)?;
        let key = format!(
            "{}:{}:{}:{}:{}",
            request, receipt["segment"], receipt["field"], receipt["index"], receipt["seq"]
        );
        let hash = ring::digest::digest(&ring::digest::SHA256, key.as_bytes());
        let mut bytes = [0; 16];
        bytes.copy_from_slice(&hash.as_ref()[..16]);
        let mut draft = EventDraft::new(EventKind::CharacterObservation);
        draft.id = EventId(uuid::Uuid::from_bytes(bytes));
        draft.actor = Some(character.to_string());
        draft.observers.insert(character);
        draft.links.push(domain::CausalLink {
            relation: domain::CausalRelation::CausedBy,
            event_id: reply.draft.id,
        });
        draft.payload.insert(
            "content".into(),
            json!(format!(
                "Unity action execution receipt (higher seq is newer): {receipt}"
            )),
        );
        draft.payload.insert("unity_action_receipt".into(), receipt);
        match self.store.event(self.branch, draft.id) {
            Ok(old) if old.draft.same_intent(&draft) => return Ok(false),
            Ok(_) => return Err(domain::TimelineError::Conflict),
            Err(domain::TimelineError::NotFound) => {}
            Err(error) => return Err(error),
        }
        let selection = self.selection();
        let admission = self.admission(character, selection)?;
        self.store.append_guarded(
            self.branch,
            at.through,
            &format!("unity-receipt:{key}"),
            json!({"request": request}),
            vec![draft],
            AppendGuard {
                selection_generation: selection.generation,
                context: Some((character, admission.context_epoch, Some(reply.draft.id))),
                accepted_reply_revision: None,
            },
        )?;
        Ok(true)
    }

    pub(crate) fn hardcore_selected(&self) -> Result<bool, domain::TimelineError> {
        #[cfg(feature = "sqlite-system")]
        if let Some(repository) = &self.selection_repository {
            return repository.hardcore_selected(self.selection());
        }
        Ok(self.store.instance_binding().is_some())
    }

    pub(crate) fn assert_sandbox_write(&self) -> Result<(), domain::TimelineError> {
        if self.store.instance_binding().is_some() {
            return Err(domain::TimelineError::Conflict);
        }
        #[cfg(feature = "sqlite-system")]
        if let Some(repository) = &self.selection_repository
            && repository.unity_sandbox_write()? != self.selection()
        {
            return Err(domain::TimelineError::ConcurrentWrite);
        }
        Ok(())
    }

    pub(crate) fn assert_gameplay_ready(&self) -> Result<(), domain::TimelineError> {
        if let Some((owner, _, _)) = self.store.instance_binding() {
            self.store.context_epoch(self.branch, owner.template())?;
        }
        #[cfg(feature = "sqlite-system")]
        if let Some(repository) = &self.selection_repository
            && repository.unity_gameplay_ready()? != self.selection()
        {
            return Err(domain::TimelineError::ConcurrentWrite);
        }
        Ok(())
    }

    pub(crate) fn session(&self) -> SessionId {
        self.session
    }

    pub(crate) fn inspect_events(
        &self,
        character: CharacterId,
        requested: Option<domain::inspection::EventTarget>,
    ) -> Result<domain::inspection::EventInspection, domain::TimelineError> {
        if self.store.instance_binding().is_some() {
            return Err(domain::TimelineError::Conflict);
        }
        self.store.inspect_events(character, self.branch, requested)
    }

    pub(crate) fn owners(&self) -> Result<Vec<domain::CharacterOwner>, domain::TimelineError> {
        self.store.owners(self.session)
    }

    /// Every session must have a persisted primary instance per template.
    /// Pre-actor SQLite databases are upgraded before the workspace is opened.
    fn require_primary_owners(&self) -> Result<(), domain::TimelineError> {
        self.require_session_primary_owners(self.session)
    }

    fn require_session_primary_owners(
        &self,
        session: SessionId,
    ) -> Result<(), domain::TimelineError> {
        let owners = self.store.owners(session)?;
        let missing = CharacterId::ALL.into_iter().find(|template| {
            !owners
                .iter()
                .any(|owner| owner.is_primary() && owner.template() == *template)
        });
        match missing {
            None => Ok(()),
            Some(_) => Err(domain::TimelineError::Storage(
                "session is missing a primary actor".into(),
            )),
        }
    }

    pub(crate) fn new() -> Self {
        let mut store = TimelineStore::new();
        let session = SessionId::new();
        let branch = BranchId::new();
        store
            .create_session(session, branch)
            .expect("fresh session must create its branch");
        let mut workspace = SessionWorkspace::default();
        workspace
            .select(&store, branch, None)
            .expect("fresh branch exists");
        let context_updates =
            Self::context_channels(&store, branch).expect("fresh branch context epochs exist");
        let commit_updates = watch::channel(()).0;
        store.attach_commit_observer(commit_updates.clone());
        Self {
            session,
            branch,
            store: Box::new(store),
            commit_updates,
            selection_updates: watch::channel(workspace.selected().expect("selection set")).0,
            context_updates,
            memory_updates: Self::memory_channels(),
            context_summaries: RefCell::new(ContextSummaryCache::default()),
            workspace,
            #[cfg(feature = "sqlite-system")]
            selection_repository: None,
        }
    }

    pub(crate) fn from_config(config: TimelineConfig) -> Result<Self, domain::TimelineError> {
        match config {
            TimelineConfig::Transient => Ok(Self::new()),
            TimelineConfig::Persistent { database } => {
                #[cfg(feature = "sqlite-system")]
                {
                    let mut repository = storage::SqliteTimelineRepository::open(&database)?;
                    let (session, root) = repository.open_or_create_session()?;
                    Self::open_workspace(repository, session, root)
                }
                #[cfg(not(feature = "sqlite-system"))]
                {
                    let _ = database;
                    Err(domain::TimelineError::Storage(
                        "persistent Timeline requires the sqlite-system feature".into(),
                    ))
                }
            }
            #[cfg(feature = "sqlite-system")]
            TimelineConfig::Sqlite {
                database,
                session,
                root,
            } => {
                use storage::SqliteTimelineRepository;
                let mut store = SqliteTimelineRepository::open(&database)?;
                store.create_session(session, root)?;
                Self::open_workspace(store, session, root)
            }
        }
    }

    #[cfg(feature = "sqlite-system")]
    fn open_workspace(
        mut store: storage::SqliteTimelineRepository,
        session: SessionId,
        root: BranchId,
    ) -> Result<Self, domain::TimelineError> {
        let commit_updates = watch::channel(()).0;
        store.attach_commit_observer(commit_updates.clone());
        store.enable_session_reader();
        let selection = match store.selection()? {
            Some(selection) => selection,
            None => store.select_branch(root, None)?,
        };
        if store.branch(selection.branch_id)?.session_id != session {
            return Err(domain::TimelineError::Conflict);
        }
        Self::from_repository(store, selection, commit_updates)
    }

    #[cfg(feature = "sqlite-system")]
    fn from_repository(
        mut store: storage::SqliteTimelineRepository,
        selection: TimelineSelection,
        commit_updates: watch::Sender<()>,
    ) -> Result<Self, domain::TimelineError> {
        store.enable_session_reader();
        let session = store.branch(selection.branch_id)?.session_id;
        let context_updates = Self::context_channels(&store, selection.branch_id)?;
        let timeline = Self {
            session,
            branch: selection.branch_id,
            selection_repository: Some(store.clone()),
            store: Box::new(store),
            commit_updates,
            workspace: SessionWorkspace::from_selection(selection),
            selection_updates: watch::channel(selection).0,
            context_updates,
            memory_updates: Self::memory_channels(),
            context_summaries: RefCell::new(ContextSummaryCache::default()),
        };
        timeline.require_primary_owners()?;
        Ok(timeline)
    }

    #[cfg(feature = "sqlite-system")]
    fn independent_view(
        &self,
        mut store: storage::SqliteTimelineRepository,
    ) -> Result<Self, domain::TimelineError> {
        let selection = store.selection()?.ok_or(domain::TimelineError::NotFound)?;
        let updates = watch::channel(()).0;
        store.attach_commit_observer(updates.clone());
        Self::from_repository(store, selection, updates)
    }

    /// Refresh after a global selection change. Only writable while Unity owns hardcore.
    pub(crate) fn sandbox_view(&self) -> Result<Self, domain::TimelineError> {
        #[cfg(feature = "sqlite-system")]
        if let Some(repository) = &self.selection_repository {
            return self.independent_view(repository.sandbox_repository()?);
        }
        Ok(Self::new())
    }

    /// Read-only primary history pinned to the newest run, including an ended run.
    pub(crate) fn hardcore_view(&self) -> Result<Option<Self>, domain::TimelineError> {
        #[cfg(feature = "sqlite-system")]
        if let Some(repository) = &self.selection_repository {
            return repository
                .hardcore_repository()?
                .map(|store| self.independent_view(store))
                .transpose();
        }
        Ok(None)
    }

    /// Sample selection, primary owner, head and reset epoch in one SQLite snapshot.
    pub(crate) fn current_primary_turn(
        &self,
        character: CharacterId,
    ) -> Result<TimelineTurn, domain::TimelineError> {
        #[cfg(feature = "sqlite-system")]
        if self.store.instance_binding().is_none()
            && let Some(repository) = &self.selection_repository
        {
            return repository.current_primary_turn(self.session, self.selection(), character);
        }
        self.capture_turn(character, None, self.anchor())
    }

    pub(crate) fn capture_turn(
        &self,
        character: CharacterId,
        trigger: Option<EventId>,
        context: ContextAnchor,
    ) -> Result<TimelineTurn, domain::TimelineError> {
        if context.branch_id != self.branch.0 {
            return Err(domain::TimelineError::Invalid(
                "generation context belongs to another timeline branch",
            ));
        }
        if self.store.instance_binding().is_some() && context.through != self.anchor().through {
            return Err(domain::TimelineError::ConcurrentWrite);
        }
        self.workspace
            .capture_at(self.store.as_ref(), character, trigger, context.through)
    }

    pub(crate) fn assert_selection(
        &self,
        selection: TimelineSelection,
    ) -> Result<(), domain::TimelineError> {
        if self.selection() != selection {
            return Err(domain::TimelineError::ConcurrentWrite);
        }
        #[cfg(feature = "sqlite-system")]
        if let Some(repository) = &self.selection_repository
            && repository.selection()? != Some(selection)
        {
            return Err(domain::TimelineError::ConcurrentWrite);
        }
        Ok(())
    }

    pub(crate) fn admission(
        &self,
        character: CharacterId,
        selection: TimelineSelection,
    ) -> Result<TimelineAdmission, domain::TimelineError> {
        self.assert_selection(selection)?;
        self.assert_gameplay_ready()?;
        Ok(TimelineAdmission {
            selection,
            context_epoch: self.store.context_epoch(self.branch, character)?,
        })
    }

    pub(crate) fn assert_admission(
        &self,
        character: CharacterId,
        admission: TimelineAdmission,
    ) -> Result<(), domain::TimelineError> {
        self.assert_selection(admission.selection)?;
        self.assert_gameplay_ready()?;
        if self.store.context_epoch(self.branch, character)? != admission.context_epoch {
            return Err(domain::TimelineError::ConcurrentWrite);
        }
        Ok(())
    }

    /// Acquire one provider-dispatch permit. The SQLite reservation remains
    /// alive outside the SessionTimeline mutex for the duration of the await.
    pub(crate) fn admit_knowledge_dispatch(
        &self,
        turn: TimelineTurn,
        sources: &[KnowledgeDispatchSource],
    ) -> Result<KnowledgeDispatchLease, domain::TimelineError> {
        self.assert_knowledge_turn(turn, false)?;
        #[cfg(feature = "sqlite-system")]
        if let Some(repository) = &self.selection_repository {
            return Ok(KnowledgeDispatchLease {
                _sqlite: Some(repository.admit_knowledge_dispatch(turn, sources)?),
            });
        }
        let _ = sources;
        Ok(KnowledgeDispatchLease {
            #[cfg(feature = "sqlite-system")]
            _sqlite: None,
        })
    }

    pub(crate) fn history_unchanged_for(
        &self,
        turn: TimelineTurn,
        current: ContextAnchor,
    ) -> Result<bool, domain::TimelineError> {
        if current.branch_id != turn.selection.branch_id.0 || current.through < turn.context_head {
            return Ok(false);
        }
        const PAGE_FACTS: usize = 64;
        let mut after = turn.context_head;
        // Only independent, unwitnessed appends may commute with a pending reply.
        // Edits and disclosures can affect an earlier fact without a direct witness.
        while after < current.through {
            let page = self.store.read(
                turn.selection.branch_id,
                after,
                Some(current.through),
                PAGE_FACTS,
                None,
            )?;
            if page.is_empty() {
                return Ok(false);
            }
            for fact in page {
                if fact.sequence != after + 1
                    || fact.draft.observers.is_empty()
                    || fact.draft.observers.contains(&turn.character)
                    || !matches!(
                        fact.draft.kind,
                        EventKind::PlayerMessage
                            | EventKind::CharacterMessage
                            | EventKind::CharacterObservation
                            | EventKind::CharacterStateChanged
                            | EventKind::CharacterWorkingStateReplaced
                            | EventKind::CharacterRelationshipChanged
                            | EventKind::CharacterVariablesChanged
                            | EventKind::CharacterMemoryChanged
                            | EventKind::UnityEvent
                    )
                {
                    return Ok(false);
                }
                after = fact.sequence;
            }
        }
        Ok(true)
    }

    pub(crate) fn assert_knowledge_turn(
        &self,
        turn: TimelineTurn,
        latest: bool,
    ) -> Result<(), domain::TimelineError> {
        self.assert_turn(turn)?;
        if latest && self.store.branch(turn.selection.branch_id)?.head_sequence != turn.context_head
        {
            return Err(domain::TimelineError::ConcurrentWrite);
        }
        Ok(())
    }

    pub(crate) fn assert_turn(&self, turn: TimelineTurn) -> Result<(), domain::TimelineError> {
        self.workspace.assert_current(self.store.as_ref(), turn)?;
        #[cfg(feature = "sqlite-system")]
        if let Some(repository) = &self.selection_repository
            && repository.selection()? != Some(turn.selection)
        {
            return Err(domain::TimelineError::ConcurrentWrite);
        }
        Ok(())
    }

    fn context_channels(
        store: &dyn TimelineRepository,
        branch: BranchId,
    ) -> Result<HashMap<CharacterId, watch::Sender<u64>>, domain::TimelineError> {
        CharacterId::ALL
            .into_iter()
            .map(|character| {
                let epoch = store.context_epoch(branch, character)?;
                Ok((character, watch::channel(epoch).0))
            })
            .collect()
    }

    fn memory_channels() -> HashMap<CharacterId, watch::Sender<u64>> {
        CharacterId::ALL
            .into_iter()
            .map(|character| (character, watch::channel(0).0))
            .collect()
    }

    /// In-process invalidation hint only. The Timeline remains the sole source of
    /// memory data, and receivers must read a new character snapshot after waking.
    pub(crate) fn observe_memory_changes(&self, character: CharacterId) -> watch::Receiver<u64> {
        self.memory_updates[&character].subscribe()
    }

    pub(crate) fn notify_memory_changed(&self, character: CharacterId) {
        self.memory_updates[&character].send_modify(|revision| {
            *revision = revision.wrapping_add(1);
        });
    }

    pub(crate) fn observe_context_epoch(&self, character: CharacterId) -> watch::Receiver<u64> {
        self.context_updates[&character].subscribe()
    }

    /// Reset is a semantic fact, not a request or a mutation of past events.
    /// The local character watcher is notified only after the guarded append commits.
    pub(crate) fn reset_character_context(
        &mut self,
        expected: TimelineSelection,
        character: CharacterId,
        id: EventId,
    ) -> Result<EventId, domain::TimelineError> {
        self.assert_selection(expected)?;
        self.assert_sandbox_write()?;
        let mut reset = EventDraft::new(EventKind::CharacterContextReset);
        reset.id = id;
        reset.observers.insert(character);
        self.store.append_sandbox(
            self.branch,
            self.anchor().through,
            &format!("context-reset:{}", id.0),
            json!({"character": character.to_string()}),
            vec![reset],
            AppendGuard {
                selection_generation: expected.generation,
                context: None,
                accepted_reply_revision: None,
            },
        )?;
        let epoch = self.store.context_epoch(self.branch, character)?;
        let sender = &self.context_updates[&character];
        if *sender.borrow() != epoch {
            sender.send_replace(epoch);
        }
        Ok(id)
    }

    /// Privileged, revisioned changes to a character's knowledge of specific
    /// existing events. This is not message routing or an implicit story transfer.
    /// History Reset remains a separate, broader CharacterContextReset event.
    #[cfg(test)]
    pub(crate) fn change_character_knowledge(
        &mut self,
        expected: TimelineSelection,
        character: CharacterId,
        operation: EventId,
        reveal: bool,
        targets: Vec<EventId>,
    ) -> Result<EventId, domain::TimelineError> {
        self.assert_selection(expected)?;
        self.assert_sandbox_write()?;
        let mut draft = EventDraft::new(if reveal {
            EventKind::CharacterKnowledgeRevealed
        } else {
            EventKind::CharacterKnowledgeForgotten
        });
        draft.id = operation;
        draft.observers.insert(character);
        draft.payload.insert(
            "event_ids".into(),
            serde_json::to_value(
                targets
                    .iter()
                    .map(|id| id.0.to_string())
                    .collect::<Vec<_>>(),
            )
            .map_err(|_| domain::TimelineError::Invalid("invalid knowledge targets"))?,
        );
        self.store.append_sandbox(
            self.branch,
            self.anchor().through,
            &format!("knowledge:{}", operation.0),
            json!({"character":character.to_string(),"reveal":reveal}),
            vec![draft],
            AppendGuard {
                selection_generation: expected.generation,
                context: None,
                accepted_reply_revision: None,
            },
        )?;
        let epoch = self.store.context_epoch(self.branch, character)?;
        self.context_updates[&character].send_replace(epoch);
        Ok(operation)
    }

    /// Invalidation, not a second version of the Timeline. Read the owner
    /// after waking; watch may coalesce commits while a projection is busy.
    pub(crate) fn observe_commits(&self) -> watch::Receiver<()> {
        self.commit_updates.subscribe()
    }

    pub(crate) fn observe_selection(&self) -> watch::Receiver<TimelineSelection> {
        self.selection_updates.subscribe()
    }

    #[cfg(feature = "sqlite-system")]
    pub(crate) fn refresh_persistent_timeline(
        &mut self,
        previous: Option<(TimelineSelection, u64)>,
    ) -> Result<Option<PersistentTimelineObservation>, domain::TimelineError> {
        let Some(repository) = &self.selection_repository else {
            return Ok(None);
        };
        let Some(observed) = repository.observe_changes(previous)? else {
            return Ok(None);
        };
        if observed.selection != self.selection() {
            let session = self.store.branch(observed.selection.branch_id)?.session_id;
            if session != self.session {
                self.require_session_primary_owners(session)?;
                self.session = session;
            }
            self.branch = observed.selection.branch_id;
            self.workspace.install_selection(observed.selection);
            self.selection_updates.send_replace(observed.selection);
            for character in CharacterId::ALL {
                self.notify_memory_changed(character);
            }
        }
        for (&character, &epoch) in &observed.epochs {
            let sender = &self.context_updates[&character];
            if *sender.borrow() != epoch {
                sender.send_replace(epoch);
            }
        }
        // Independent connections/processes do not share the local watch.
        self.commit_updates.send_replace(());
        Ok(Some(observed))
    }

    pub(crate) fn selection(&self) -> TimelineSelection {
        self.workspace
            .selected()
            .expect("active timeline selection exists")
    }

    pub(crate) fn select_branch(
        &mut self,
        branch: BranchId,
        expected: TimelineSelection,
    ) -> Result<TimelineSelection, domain::TimelineError> {
        if self.store.branch(branch)?.session_id != self.session {
            return Err(domain::TimelineError::Conflict);
        }
        if self.store.instance_binding().is_some() {
            return Err(domain::TimelineError::Conflict);
        }
        if self.workspace.selected() != Some(expected) {
            return Err(domain::TimelineError::ConcurrentWrite);
        }
        let epochs = CharacterId::ALL
            .into_iter()
            .map(|character| {
                self.store
                    .context_epoch(branch, character)
                    .map(|epoch| (character, epoch))
            })
            .collect::<Result<Vec<_>, _>>()?;
        #[cfg(feature = "sqlite-system")]
        let new_selection = if let Some(repository) = &mut self.selection_repository {
            repository.select_branch(branch, Some(expected))?
        } else {
            self.workspace
                .select(self.store.as_ref(), branch, Some(expected))?
        };
        #[cfg(not(feature = "sqlite-system"))]
        let new_selection = self
            .workspace
            .select(self.store.as_ref(), branch, Some(expected))?;
        self.workspace.install_selection(new_selection);
        self.branch = branch;
        for (character, epoch) in epochs {
            self.context_updates[&character].send_replace(epoch);
        }
        self.selection_updates.send_replace(new_selection);
        for character in CharacterId::ALL {
            self.notify_memory_changed(character);
        }
        Ok(new_selection)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn fork_and_select_checkpoint(
        &mut self,
        checkpoint: EventId,
        child: BranchId,
        expected: TimelineSelection,
        expected_parent_head: u64,
    ) -> Result<TimelineSelection, domain::TimelineError> {
        self.fork_and_select_anchor(
            checkpoint,
            None,
            child,
            expected,
            expected_parent_head,
            None,
        )
    }

    #[cfg_attr(not(test), allow(dead_code))]
    /// Owner-only historical input fork; this does not admit or enqueue a
    /// Regenerate request and must never be exposed as that operation.
    pub(crate) fn fork_and_select_player_input(
        &mut self,
        input: EventId,
        character: CharacterId,
        child: BranchId,
        expected: TimelineSelection,
        expected_parent_head: u64,
    ) -> Result<TimelineSelection, domain::TimelineError> {
        self.fork_and_select_anchor(
            input,
            Some(character),
            child,
            expected,
            expected_parent_head,
            None,
        )
    }

    /// Owner-local receipt validation and the selected historical fork form one
    /// guarded operation. No queue reservation, request admission or accepted
    /// Regenerate is implied; callers must not expose this as a chat action.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn fork_and_select_regenerate_source(
        &mut self,
        source: RegenerateSource,
        child: BranchId,
        expected: TimelineSelection,
        expected_parent_head: u64,
    ) -> Result<TimelineSelection, domain::TimelineError> {
        self.validate_regenerate_source(source, expected, expected_parent_head)?;
        self.fork_and_select_player_input(
            source.original_input,
            source.character,
            child,
            expected,
            expected_parent_head,
        )
    }

    /// Captures the child knowledge epoch before committing the historical
    /// fork. After selection changes no fallible repository read remains.
    /// This is an owner primitive, not a durable request-acceptance receipt.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn fork_and_admit_regenerate_source(
        &mut self,
        source: RegenerateSource,
        child: BranchId,
        expected: TimelineSelection,
        expected_parent_head: u64,
        receipt: &RegenerateAdmissionReceipt,
    ) -> Result<TimelineAdmission, domain::TimelineError> {
        self.validate_regenerate_source(source, expected, expected_parent_head)?;
        if receipt.parent_branch != expected.branch_id
            || receipt.parent_head != expected_parent_head
            || receipt.parent_generation != expected.generation
            || receipt.child_branch != child
            || receipt.accepted_request != source.accepted_request
            || receipt.accepted_message != source.accepted_message
            || receipt.original_input != source.original_input
            || receipt.character != source.character
        {
            return Err(domain::TimelineError::Invalid(
                "regenerate admission receipt mismatched",
            ));
        }
        let input = self.store.event(self.branch, source.original_input)?;
        let context_epoch =
            self.store
                .context_epoch_at(self.branch, source.character, Some(input.sequence))?;
        let selection = self.fork_and_select_anchor(
            source.original_input,
            Some(source.character),
            child,
            expected,
            expected_parent_head,
            Some(receipt),
        )?;
        Ok(TimelineAdmission {
            selection,
            context_epoch,
        })
    }

    pub(crate) fn regenerate_admission_receipt(
        &self,
        branch: BranchId,
    ) -> Result<Option<RegenerateAdmissionReceipt>, domain::TimelineError> {
        let info = self.store.branch(branch)?;
        if info.parent.is_none() {
            return Ok(None);
        }
        let marker = self
            .store
            .read(
                branch,
                info.fork_sequence,
                Some(info.fork_sequence + 1),
                1,
                None,
            )?
            .into_iter()
            .next()
            .filter(|fact| fact.branch_id == branch && fact.draft.kind == EventKind::BranchCreated)
            .ok_or(domain::TimelineError::NotFound)?;
        RegenerateAdmissionReceipt::from_marker(&marker.draft.payload)
    }

    /// Read-only recovery diagnostic. Consume the same bounded source pages as
    /// the recovery pager rather than scanning the full event or branch history.
    /// The returned Vec is inherently unbounded; callers needing bounded memory
    /// must use `enumerate_regenerate_admissions_page` directly.
    /// A concurrent writer or selection A→B→A invalidates the scan.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn enumerate_regenerate_admissions(
        &self,
        character: CharacterId,
    ) -> Result<Vec<RegenerateRecoverySnapshot>, domain::TimelineError> {
        let mut snapshots = Vec::new();
        let mut cursor = None;
        loop {
            let page = self.enumerate_regenerate_admissions_page(character, 128, cursor)?;
            snapshots.extend(page.entries);
            if let Some(next) = page.next {
                cursor = Some(next);
            } else {
                return Ok(snapshots);
            }
        }
    }

    /// Bounded, read-only keyset enumeration. The next cursor is valid only
    /// while both fact revision and persisted active-selection generation match.
    /// A page cannot authorize replay of an unknown provider invocation.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn enumerate_regenerate_admissions_page(
        &self,
        character: CharacterId,
        limit: usize,
        cursor: Option<RegenerateAdmissionCursor>,
    ) -> Result<RegenerateAdmissionPage, domain::TimelineError> {
        if !(1..=128).contains(&limit) {
            return Err(domain::TimelineError::Invalid(
                "invalid regenerate page size",
            ));
        }
        let session = self.session;
        let revision = self.store.enumeration_revision()?;
        #[cfg(feature = "sqlite-system")]
        let selection = if let Some(repository) = &self.selection_repository {
            repository
                .selection()?
                .ok_or(domain::TimelineError::NotFound)?
        } else {
            self.selection()
        };
        #[cfg(not(feature = "sqlite-system"))]
        let selection = self.selection();
        if let Some(cursor) = cursor
            && (cursor.session != session || cursor.character != character)
        {
            return Err(domain::TimelineError::Conflict);
        }
        if let Some(cursor) = cursor
            && (cursor.revision != revision || cursor.selection != selection)
        {
            return Err(domain::TimelineError::ConcurrentWrite);
        }
        let after = cursor.map(|cursor| cursor.after);
        let candidates =
            self.store
                .regenerate_admission_branches_page(session, character, after, limit + 1)?;
        if candidates.windows(2).any(|pair| pair[0].0 >= pair[1].0)
            || candidates
                .first()
                .is_some_and(|first| after.is_some_and(|after| first.0 <= after.0))
            || candidates.len() > limit + 1
        {
            return Err(domain::TimelineError::Conflict);
        }
        let has_more = candidates.len() > limit;
        let mut entries = Vec::with_capacity(candidates.len().min(limit));
        for child in candidates.into_iter().take(limit) {
            let info = self.store.branch(child)?;
            let receipt =
                self.regenerate_admission_receipt(child)?
                    .ok_or(domain::TimelineError::Invalid(
                        "missing regenerate admission marker",
                    ))?;
            if info.session_id != session
                || info.parent != Some(receipt.parent_branch)
                || receipt.character != character
                || receipt.child_branch != child
            {
                return Err(domain::TimelineError::Conflict);
            }
            if self.store.regenerate_admission_request_duplicate(
                session,
                child,
                receipt.request.0,
            )? {
                return Err(domain::TimelineError::Conflict);
            }
            receipt.validate(
                self.store.as_ref(),
                receipt.parent_branch,
                child,
                receipt.original_input,
                character,
            )?;
            entries.push(self.reconcile_regenerate(child, receipt.request)?);
        }
        if self.store.enumeration_revision()? != revision {
            return Err(domain::TimelineError::ConcurrentWrite);
        }
        #[cfg(feature = "sqlite-system")]
        if let Some(repository) = &self.selection_repository {
            if repository.selection()? != Some(selection) {
                return Err(domain::TimelineError::ConcurrentWrite);
            }
        } else if self.selection() != selection {
            return Err(domain::TimelineError::ConcurrentWrite);
        }
        #[cfg(not(feature = "sqlite-system"))]
        if self.selection() != selection {
            return Err(domain::TimelineError::ConcurrentWrite);
        }
        let next = if has_more {
            entries.last().map(|entry| RegenerateAdmissionCursor {
                session,
                character,
                after: entry.admission.child_branch,
                revision,
                selection,
            })
        } else {
            None
        };
        Ok(RegenerateAdmissionPage { entries, next })
    }

    /// Inspect one admitted historical fork after an uncertain shutdown.
    /// This is a strictly read-only operation: an absent accepted reply means
    /// dispatch is unknown, NOT cancelled, failed, or safe to repeat.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn reconcile_regenerate(
        &self,
        child: BranchId,
        request: RequestId,
    ) -> Result<RegenerateRecoverySnapshot, domain::TimelineError> {
        let info = self.store.branch(child)?;
        if info.parent.is_none() {
            return Err(domain::TimelineError::Invalid(
                "regenerate recovery requires a child branch",
            ));
        }
        let admission =
            self.regenerate_admission_receipt(child)?
                .ok_or(domain::TimelineError::Invalid(
                    "branch has no durable regenerate admission",
                ))?;
        if admission.request != request {
            return Err(domain::TimelineError::Conflict);
        }
        let facts = self.store.regenerate_request_facts(child, request.0)?;
        let abandoned = domain::abandoned_regenerate(&facts, request.0)?;
        let may_have_dispatched = domain::dispatch_may_have_started(&facts, request.0)?;
        let mut accepted = None;
        for fact in &facts {
            if domain::accepted_reply_request(fact, admission.character) == Some(request.0)
                && accepted.replace(fact).is_some()
            {
                return Err(domain::TimelineError::Conflict);
            }
        }
        let outcome = match accepted {
            None => match (abandoned, may_have_dispatched) {
                (Some(fact), _) => RegenerateRecoveryOutcome::Abandoned(fact.draft.id),
                (None, Some(fact)) => RegenerateRecoveryOutcome::MayHaveDispatched(fact.draft.id),
                (None, None) => RegenerateRecoveryOutcome::DispatchUnknown,
            },
            Some(accepted) => {
                if abandoned.is_some() {
                    return Err(domain::TimelineError::Conflict);
                }
                if accepted.branch_id != child
                    || accepted.sequence <= info.fork_sequence + 1
                    || accepted.draft.links.len() != 1
                    || accepted.draft.links[0].relation != CausalRelation::ReplyTo
                    || accepted.draft.links[0].event_id != admission.original_input
                    || accepted
                        .draft
                        .payload
                        .get("reply_to")
                        .and_then(|value| value.as_str())
                        != Some(admission.original_input.0.to_string().as_str())
                {
                    return Err(domain::TimelineError::Invalid(
                        "regenerate acceptance has invalid causal source",
                    ));
                }
                RegenerateRecoveryOutcome::AcceptedReply(accepted.draft.id)
            }
        };
        #[cfg(feature = "sqlite-system")]
        let selection = if let Some(repository) = &self.selection_repository {
            repository
                .selection()?
                .ok_or(domain::TimelineError::NotFound)?
        } else {
            self.selection()
        };
        #[cfg(not(feature = "sqlite-system"))]
        let selection = self.selection();
        Ok(RegenerateRecoverySnapshot {
            admission,
            selection,
            outcome,
        })
    }

    /// Durably authorize at most one potential provider invocation. The event
    /// is written BEFORE calling external code. After a crash this is only
    /// "may have dispatched", never confirmation or a replay permit.
    pub(crate) fn permit_regenerate_dispatch(
        &mut self,
        child: BranchId,
        request: RequestId,
        expected: TimelineSelection,
    ) -> Result<EventId, domain::TimelineError> {
        self.assert_selection(expected)?;
        if child != self.branch || expected.branch_id != child {
            return Err(domain::TimelineError::ConcurrentWrite);
        }
        let admission =
            self.regenerate_admission_receipt(child)?
                .ok_or(domain::TimelineError::Invalid(
                    "branch has no durable regenerate admission",
                ))?;
        if admission.request != request {
            return Err(domain::TimelineError::Conflict);
        }
        let world = self.store.world(child)?;
        if domain::dispatch_may_have_started(&world, request.0)?.is_some()
            || domain::abandoned_regenerate(&world, request.0)?.is_some()
            || self
                .store
                .accepted_reply_at(child, admission.character, request.0, None)?
                .is_some()
        {
            return Err(domain::TimelineError::Conflict);
        }
        let mut draft = EventDraft::new(EventKind::RegenerateMayHaveDispatched);
        let id = draft.id;
        draft
            .payload
            .insert("request_id".into(), json!(request.0.to_string()));
        self.store.append_guarded(
            child,
            self.store.branch(child)?.head_sequence,
            &format!("regenerate-dispatch:{}", request.0),
            json!({"request_id": request.0.to_string()}),
            vec![draft],
            AppendGuard {
                selection_generation: expected.generation,
                context: None,
                accepted_reply_revision: None,
            },
        )?;
        Ok(id)
    }

    /// Terminally suppress late acceptance in this Timeline world. This does
    /// not cancel any already-dispatched external provider invocation.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn abandon_regenerate(
        &mut self,
        child: BranchId,
        request: RequestId,
        expected: TimelineSelection,
    ) -> Result<EventId, domain::TimelineError> {
        self.assert_selection(expected)?;
        if child != self.branch || expected.branch_id != child {
            return Err(domain::TimelineError::ConcurrentWrite);
        }
        let admission =
            self.regenerate_admission_receipt(child)?
                .ok_or(domain::TimelineError::Invalid(
                    "branch has no durable regenerate admission",
                ))?;
        if admission.request != request {
            return Err(domain::TimelineError::Conflict);
        }
        let world = self.store.world(child)?;
        if let Some(fact) = domain::abandoned_regenerate(&world, request.0)? {
            return Ok(fact.draft.id);
        }
        let mut draft = EventDraft::new(EventKind::RegenerateAbandoned);
        let id = draft.id;
        draft
            .payload
            .insert("request_id".into(), json!(request.0.to_string()));
        self.store.append_guarded(
            child,
            self.store.branch(child)?.head_sequence,
            &format!("regenerate-abandon:{}", request.0),
            json!({"request_id": request.0.to_string()}),
            vec![draft],
            AppendGuard {
                selection_generation: expected.generation,
                context: None,
                accepted_reply_revision: None,
            },
        )?;
        Ok(id)
    }

    /// A request may be cancelled after its selected child becomes historical.
    /// The admitted RequestId and native branch head CAS, rather than the
    /// current UI selection, fence this terminal append.
    pub(crate) fn abandon_regenerate_request(
        &mut self,
        child: BranchId,
        request: RequestId,
        admitted: TimelineSelection,
    ) -> Result<EventId, domain::TimelineError> {
        if child != admitted.branch_id {
            return Err(domain::TimelineError::ConcurrentWrite);
        }
        let receipt =
            self.regenerate_admission_receipt(child)?
                .ok_or(domain::TimelineError::Invalid(
                    "branch has no durable regenerate admission",
                ))?;
        if receipt.request != request {
            return Err(domain::TimelineError::Conflict);
        }
        let world = self.store.world(child)?;
        if let Some(fact) = domain::abandoned_regenerate(&world, request.0)? {
            return Ok(fact.draft.id);
        }
        if self
            .store
            .accepted_reply_at(child, receipt.character, request.0, None)?
            .is_some()
        {
            return Err(domain::TimelineError::Conflict);
        }
        let mut draft = EventDraft::new(EventKind::RegenerateAbandoned);
        let id = draft.id;
        draft
            .payload
            .insert("request_id".into(), json!(request.0.to_string()));
        self.store.append(
            child,
            self.store.branch(child)?.head_sequence,
            &format!("regenerate-abandon:{}", request.0),
            json!({"request_id": request.0.to_string()}),
            vec![draft],
        )?;
        Ok(id)
    }

    /// Locate a same-branch admission by canonical RequestId. A legacy child
    /// BranchCreated receipt never substitutes for this explicit marker.
    fn same_branch_regenerate_receipt(
        &self,
        branch: BranchId,
        request: RequestId,
    ) -> Result<(SameBranchRegenerateReceipt, u64), domain::TimelineError> {
        let mut found = None;
        for fact in self.store.world(branch)? {
            if fact.branch_id != branch || fact.draft.kind != EventKind::RegenerateAdmitted {
                continue;
            }
            let receipt = SameBranchRegenerateReceipt::from_fact(&fact.draft)?;
            if receipt.request == request
                && (receipt.branch != branch || found.replace((receipt, fact.sequence)).is_some())
            {
                return Err(domain::TimelineError::Conflict);
            }
        }
        found.ok_or(domain::TimelineError::NotFound)
    }

    /// Inspect only the durable facts; no registry re-creation or provider replay.
    pub(crate) fn reconcile_same_branch_regenerate(
        &self,
        branch: BranchId,
        request: RequestId,
    ) -> Result<SameBranchRegenerateRecoverySnapshot, domain::TimelineError> {
        let (admission, admitted_at) = self.same_branch_regenerate_receipt(branch, request)?;
        let facts = self.store.regenerate_request_facts(branch, request.0)?;
        let abandoned = domain::abandoned_regenerate(&facts, request.0)?;
        let dispatched = domain::dispatch_may_have_started(&facts, request.0)?;
        let mut accepted = None;
        for fact in &facts {
            if domain::accepted_reply_request(fact, admission.character) == Some(request.0)
                && (fact.branch_id != branch
                    || fact.sequence <= admitted_at
                    || fact
                        .draft
                        .links
                        .iter()
                        .filter(|link| link.relation == CausalRelation::ReplyTo)
                        .map(|link| link.event_id)
                        .collect::<Vec<_>>()
                        != vec![admission.original_input]
                    || fact.draft.payload.get("reply_to").and_then(|v| v.as_str())
                        != Some(admission.original_input.0.to_string().as_str())
                    || accepted.replace(fact).is_some())
            {
                return Err(domain::TimelineError::Conflict);
            }
        }
        if accepted.is_some() && abandoned.is_some() {
            return Err(domain::TimelineError::Conflict);
        }
        let outcome = match (accepted, abandoned, dispatched) {
            (Some(fact), _, _) => RegenerateRecoveryOutcome::AcceptedReply(fact.draft.id),
            (None, Some(fact), _) => RegenerateRecoveryOutcome::Abandoned(fact.draft.id),
            (None, None, Some(fact)) => RegenerateRecoveryOutcome::MayHaveDispatched(fact.draft.id),
            (None, None, None) => RegenerateRecoveryOutcome::DispatchUnknown,
        };
        Ok(SameBranchRegenerateRecoverySnapshot { admission, outcome })
    }

    /// Durable one-shot pre-provider fence for a same-branch admission.
    /// A crash after this commit is an uncertain dispatch, not a replay permit.
    pub(crate) fn permit_same_branch_regenerate_dispatch(
        &mut self,
        branch: BranchId,
        request: RequestId,
        expected: TimelineSelection,
    ) -> Result<EventId, domain::TimelineError> {
        self.assert_selection(expected)?;
        if self.branch != branch || expected.branch_id != branch {
            return Err(domain::TimelineError::ConcurrentWrite);
        }
        let snapshot = self.reconcile_same_branch_regenerate(branch, request)?;
        if expected.generation != snapshot.admission.selection_generation {
            return Err(domain::TimelineError::ConcurrentWrite);
        }
        let expected_epoch = if snapshot.admission.forget_operation.is_some() {
            snapshot.admission.source_head + 2
        } else {
            self.store.context_epoch_at(
                branch,
                snapshot.admission.character,
                Some(snapshot.admission.source_head),
            )?
        };
        if self
            .store
            .context_epoch(branch, snapshot.admission.character)?
            != expected_epoch
        {
            return Err(domain::TimelineError::ConcurrentWrite);
        }
        if snapshot.outcome != RegenerateRecoveryOutcome::DispatchUnknown {
            return Err(domain::TimelineError::Conflict);
        }
        let mut draft = EventDraft::new(EventKind::RegenerateMayHaveDispatched);
        let id = draft.id;
        draft
            .payload
            .insert("request_id".into(), json!(request.0.to_string()));
        self.store.append_guarded(
            branch,
            self.store.branch(branch)?.head_sequence,
            &format!("regenerate-dispatch:{}", request.0),
            json!({"request_id": request.0.to_string()}),
            vec![draft],
            AppendGuard {
                selection_generation: expected.generation,
                context: None,
                accepted_reply_revision: None,
            },
        )?;
        Ok(id)
    }

    /// The terminal append is bound to the original request's branch, even
    /// when the user has changed the active Timeline selection since admission.
    pub(crate) fn abandon_same_branch_regenerate_request(
        &mut self,
        branch: BranchId,
        request: RequestId,
    ) -> Result<EventId, domain::TimelineError> {
        let snapshot = self.reconcile_same_branch_regenerate(branch, request)?;
        if let RegenerateRecoveryOutcome::Abandoned(id) = snapshot.outcome {
            return Ok(id);
        }
        if matches!(
            snapshot.outcome,
            RegenerateRecoveryOutcome::AcceptedReply(_)
        ) {
            return Err(domain::TimelineError::Conflict);
        }
        let mut draft = EventDraft::new(EventKind::RegenerateAbandoned);
        let id = draft.id;
        draft
            .payload
            .insert("request_id".into(), json!(request.0.to_string()));
        self.store.append(
            branch,
            self.store.branch(branch)?.head_sequence,
            &format!("regenerate-abandon:{}", request.0),
            json!({"request_id": request.0.to_string()}),
            vec![draft],
        )?;
        Ok(id)
    }

    /// Read-only, single-world proposal for the non-fork Regenerate design.
    /// This cannot be committed separately from the new request admission.
    pub(crate) fn plan_knowledge_regenerate(
        &self,
        source: RegenerateSource,
        expected: TimelineSelection,
        expected_head: u64,
    ) -> Result<RegenerateKnowledgePlan, domain::TimelineError> {
        self.assert_selection(expected)?;
        if self.branch != expected.branch_id
            || self.store.branch(self.branch)?.head_sequence != expected_head
        {
            return Err(domain::TimelineError::ConcurrentWrite);
        }
        let facts = self.store.world(self.branch)?;
        let accepted = self
            .store
            .accepted_reply_at(
                self.branch,
                source.character,
                source.accepted_request.0,
                Some(expected_head),
            )?
            .filter(|fact| fact.draft.id == source.accepted_message)
            .ok_or(domain::TimelineError::Invalid(
                "unknown accepted regenerate source",
            ))?;
        let input = self.store.event(self.branch, source.original_input)?;
        let valid_reply = accepted
            .draft
            .links
            .iter()
            .filter(|link| link.relation == CausalRelation::ReplyTo)
            .collect::<Vec<_>>();
        if input.draft.kind != EventKind::PlayerMessage
            || input.draft.actor.as_deref() != Some("player")
            || !input.draft.observers.contains(&source.character)
            || input.sequence >= accepted.sequence
            || valid_reply.len() != 1
            || valid_reply[0].event_id != source.original_input
            || accepted
                .draft
                .payload
                .get("reply_to")
                .and_then(serde_json::Value::as_str)
                != Some(source.original_input.0.to_string().as_str())
        {
            return Err(domain::TimelineError::Invalid(
                "regenerate source has invalid causality",
            ));
        }
        let view = MitaView::from_facts(self.branch, expected_head, source.character, &facts);
        if !view
            .messages()
            .iter()
            .any(|message| message.event_id == source.accepted_message)
            || !view
                .messages()
                .iter()
                .any(|message| message.event_id == source.original_input)
        {
            return Err(domain::TimelineError::Invalid(
                "regenerate source is not visible",
            ));
        }
        let hide_messages = view
            .messages()
            .iter()
            .filter(|message| {
                message.sequence >= accepted.sequence
                    && message.kind == EventKind::CharacterMessage
                    && message.speaker.as_deref() == Some(source.character.as_str())
            })
            .map(|message| message.event_id)
            .collect::<Vec<_>>();
        let mut selected = hide_messages
            .iter()
            .copied()
            .collect::<std::collections::HashSet<_>>();
        let mut related_effects = Vec::new();
        for fact in facts
            .iter()
            .filter(|fact| fact.sequence > accepted.sequence)
        {
            if fact.draft.actor.as_deref() != Some(source.character.as_str())
                || !matches!(
                    fact.draft.kind,
                    EventKind::CharacterStateChanged
                        | EventKind::CharacterWorkingStateReplaced
                        | EventKind::CharacterRelationshipChanged
                        | EventKind::CharacterVariablesChanged
                        | EventKind::CharacterMemoryChanged
                )
            {
                continue;
            }
            if fact.draft.links.iter().any(|link| {
                link.relation == CausalRelation::CausedBy && selected.contains(&link.event_id)
            }) {
                related_effects.push(fact.draft.id);
                selected.insert(fact.draft.id);
            }
        }
        let forget_events = facts
            .iter()
            .filter(|fact| selected.contains(&fact.draft.id))
            .map(|fact| {
                self.store
                    .knows(
                        self.branch,
                        source.character,
                        fact.draft.id,
                        Some(expected_head),
                    )
                    .map(|known| known.then_some(fact.draft.id))
            })
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
        Ok(RegenerateKnowledgePlan {
            source,
            selection: expected,
            head: expected_head,
            hide_messages,
            forget_events,
            related_effects,
        })
    }

    /// The only same-branch durable admission preparation. Caller MUST first
    /// reserve its queue permit and freeze settings/preset/prompt; the request
    /// lifecycle is not wired to this receipt until dispatch and cancellation
    /// are migrated from fork markers.
    #[allow(dead_code)]
    pub(crate) fn admit_same_branch_regenerate(
        &mut self,
        proposed: &RegenerateKnowledgePlan,
        receipt: &SameBranchRegenerateReceipt,
        marker_id: EventId,
    ) -> Result<TimelineAdmission, domain::TimelineError> {
        let source = proposed.source;
        if receipt.request == source.accepted_request
            || receipt.request.0.is_nil()
            || receipt.accepted_request != source.accepted_request
            || receipt.accepted_message != source.accepted_message
            || receipt.original_input != source.original_input
            || receipt.character != source.character
            || receipt.branch != proposed.selection.branch_id
            || receipt.source_head != proposed.head
            || receipt.selection_generation != proposed.selection.generation
            || receipt.hidden_messages != proposed.hide_messages
            || receipt.forgotten_events != proposed.forget_events
            || receipt.hidden_messages.is_empty()
            || receipt.configuration.provider_model.trim().is_empty()
            || receipt
                .configuration
                .prompt_set
                .as_deref()
                .is_some_and(|s| s.trim().is_empty())
            || marker_id == receipt.hide_operation
            || receipt
                .forget_operation
                .is_some_and(|id| id == marker_id || id == receipt.hide_operation)
            || receipt.forget_operation.is_some() != !receipt.forgotten_events.is_empty()
        {
            return Err(domain::TimelineError::Invalid(
                "invalid same-branch regenerate admission",
            ));
        }
        let plan = self.plan_knowledge_regenerate(source, proposed.selection, proposed.head)?;
        if &plan != proposed || !plan.related_effects.is_empty() {
            return Err(domain::TimelineError::Invalid(
                "stale regenerate knowledge plan",
            ));
        }
        self.assert_regenerate_effects_safe(&plan)?;
        let mut drafts = vec![
            MessageAction::Hide {
                targets: plan.hide_messages.clone(),
            }
            .into_draft(receipt.hide_operation, source.character),
        ];
        if let Some(id) = receipt.forget_operation {
            let mut forget = EventDraft::new(EventKind::CharacterKnowledgeForgotten);
            forget.id = id;
            forget.observers.insert(source.character);
            forget.payload.insert(
                "event_ids".into(),
                json!(
                    plan.forget_events
                        .iter()
                        .map(|id| id.0.to_string())
                        .collect::<Vec<_>>()
                ),
            );
            drafts.push(forget);
        }
        drafts.push(receipt.draft(marker_id)?);
        self.store.append_guarded(
            self.branch,
            plan.head,
            &format!("regenerate-admission:{}", receipt.request.0),
            json!({"request": receipt.request.0.to_string(), "character": source.character.to_string()}),
            drafts,
            AppendGuard {
                selection_generation: plan.selection.generation,
                context: None,
                accepted_reply_revision: None,
            },
        )?;
        let epoch = self.store.context_epoch(self.branch, source.character)?;
        self.context_updates[&source.character].send_replace(epoch);
        self.notify_memory_changed(source.character);
        self.admission(source.character, plan.selection)
    }

    fn assert_regenerate_effects_safe(
        &self,
        plan: &RegenerateKnowledgePlan,
    ) -> Result<(), domain::TimelineError> {
        let accepted_sequence = self
            .store
            .event(self.branch, plan.source.accepted_message)?
            .sequence;
        if self.store.world(self.branch)?.iter().any(|fact| {
            fact.sequence >= accepted_sequence
                && fact.draft.actor.as_deref() == Some(plan.source.character.as_str())
                && matches!(
                    fact.draft.kind,
                    EventKind::CharacterStateChanged
                        | EventKind::CharacterWorkingStateReplaced
                        | EventKind::CharacterRelationshipChanged
                        | EventKind::CharacterVariablesChanged
                        | EventKind::CharacterMemoryChanged
                        | EventKind::GameAction
                        | EventKind::GameStateCaptured
                )
        }) {
            return Err(domain::TimelineError::Invalid(
                "regenerate needs explicit reconciliation of stateful effects",
            ));
        }
        Ok(())
    }

    /// Atomically apply only the character-scoped knowledge/presentation changes
    /// of a prevalidated Regenerate plan. This is NOT request admission: no caller
    /// may expose it until a durable same-branch receipt and queue permit join
    /// this exact transaction. In particular it never selects or forks a branch.
    #[allow(dead_code)]
    pub(crate) fn commit_regenerate_knowledge_controls(
        &mut self,
        proposed: &RegenerateKnowledgePlan,
        hide_operation: EventId,
        forget_operation: EventId,
    ) -> Result<ContextAnchor, domain::TimelineError> {
        if hide_operation == forget_operation || proposed.hide_messages.is_empty() {
            return Err(domain::TimelineError::Invalid(
                "regenerate controls need distinct operations and visible replies",
            ));
        }
        let checked =
            self.plan_knowledge_regenerate(proposed.source, proposed.selection, proposed.head)?;
        if checked != *proposed || !checked.related_effects.is_empty() {
            return Err(domain::TimelineError::Invalid(
                "regenerate plan is stale or needs effect reconciliation",
            ));
        }
        self.assert_regenerate_effects_safe(&checked)?;
        let mut drafts = vec![
            MessageAction::Hide {
                targets: checked.hide_messages.clone(),
            }
            .into_draft(hide_operation, checked.source.character),
        ];
        if !checked.forget_events.is_empty() {
            let mut forget = EventDraft::new(EventKind::CharacterKnowledgeForgotten);
            forget.id = forget_operation;
            forget.observers.insert(checked.source.character);
            forget.payload.insert(
                "event_ids".into(),
                json!(
                    checked
                        .forget_events
                        .iter()
                        .map(|id| id.0.to_string())
                        .collect::<Vec<_>>()
                ),
            );
            drafts.push(forget);
        }
        let committed = self.store.append_guarded(
            self.branch,
            checked.head,
            &format!("regenerate-controls:{hide_operation:?}:{forget_operation:?}"),
            json!({
                "character": checked.source.character.to_string(),
                "accepted_message": checked.source.accepted_message.0.to_string(),
                "original_input": checked.source.original_input.0.to_string(),
            }),
            drafts,
            AppendGuard {
                selection_generation: checked.selection.generation,
                context: None,
                accepted_reply_revision: None,
            },
        )?;
        let epoch = self
            .store
            .context_epoch(self.branch, checked.source.character)?;
        self.context_updates[&checked.source.character].send_replace(epoch);
        self.notify_memory_changed(checked.source.character);
        Ok(ContextAnchor {
            branch_id: self.branch.0,
            through: committed
                .last()
                .expect("at least one regenerate control")
                .sequence,
        })
    }

    fn validate_regenerate_source(
        &self,
        source: RegenerateSource,
        expected: TimelineSelection,
        expected_parent_head: u64,
    ) -> Result<(), domain::TimelineError> {
        self.assert_selection(expected)?;
        if self.branch != expected.branch_id
            || self.store.branch(self.branch)?.head_sequence != expected_parent_head
        {
            return Err(domain::TimelineError::ConcurrentWrite);
        }
        let facts = self.store.world(self.branch)?;
        let visible =
            MitaView::from_facts(self.branch, expected_parent_head, source.character, &facts);
        let messages = visible.messages();
        let latest = messages
            .iter()
            .rev()
            .find(|message| {
                message.role == domain::MessageRole::Assistant
                    && message.speaker.as_deref() == Some(source.character.as_str())
            })
            .ok_or(domain::TimelineError::Invalid("no visible accepted reply"))?;
        if latest.event_id != source.accepted_message
            || latest.request_id != Some(source.accepted_request)
        {
            return Err(domain::TimelineError::Invalid(
                "regenerate source is not the latest accepted reply",
            ));
        }
        let receipt = self
            .store
            .accepted_reply_at(
                self.branch,
                source.character,
                source.accepted_request.0,
                Some(expected_parent_head),
            )?
            .filter(|fact| fact.draft.id == source.accepted_message)
            .ok_or(domain::TimelineError::Invalid(
                "regenerate request has no canonical acceptance receipt",
            ))?;
        let mut replies = receipt
            .draft
            .links
            .iter()
            .filter(|link| link.relation == CausalRelation::ReplyTo);
        if replies.next().map(|link| link.event_id) != Some(source.original_input)
            || replies.next().is_some()
            || receipt
                .draft
                .payload
                .get("reply_to")
                .and_then(serde_json::Value::as_str)
                != Some(source.original_input.0.to_string().as_str())
        {
            return Err(domain::TimelineError::Invalid(
                "regenerate receipt does not refer to original player input",
            ));
        }
        let input = self.store.event(self.branch, source.original_input)?;
        if input.draft.kind != EventKind::PlayerMessage
            || input.draft.actor.as_deref() != Some("player")
            || !input.draft.observers.contains(&source.character)
            || input.sequence >= receipt.sequence
            || !messages.iter().any(|message| {
                message.event_id == source.original_input
                    && message.role == domain::MessageRole::User
                    && message.speaker.as_deref() == Some("player")
                    && message.sequence < receipt.sequence
            })
        {
            return Err(domain::TimelineError::Invalid(
                "original player input is not visible and causally prior",
            ));
        }
        Ok(())
    }

    fn fork_and_select_anchor(
        &mut self,
        anchor: EventId,
        player_recipient: Option<CharacterId>,
        child: BranchId,
        expected: TimelineSelection,
        expected_parent_head: u64,
        admission: Option<&RegenerateAdmissionReceipt>,
    ) -> Result<TimelineSelection, domain::TimelineError> {
        self.assert_selection(expected)?;
        if self.branch != expected.branch_id
            || self.store.branch(self.branch)?.head_sequence != expected_parent_head
        {
            return Err(domain::TimelineError::ConcurrentWrite);
        }
        if self.store.branch(child).is_ok() {
            return Err(domain::TimelineError::Conflict);
        }
        let source = self.store.event(self.branch, anchor)?;
        match player_recipient {
            None if source.draft.kind != EventKind::Checkpoint => {
                return Err(domain::TimelineError::Invalid("fork requires a checkpoint"));
            }
            Some(character) => {
                if source.draft.kind != EventKind::PlayerMessage
                    || source.draft.actor.as_deref() != Some("player")
                    || !source.draft.observers.contains(&character)
                {
                    return Err(domain::TimelineError::Invalid(
                        "fork requires an addressed player input",
                    ));
                }
                let world = self.store.world(self.branch)?;
                if !MitaView::from_facts(self.branch, expected_parent_head, character, &world)
                    .messages()
                    .iter()
                    .any(|message| message.event_id == anchor)
                {
                    return Err(domain::TimelineError::Invalid(
                        "player input is not currently visible",
                    ));
                }
            }
            _ => {}
        }
        let next_generation = expected
            .generation
            .checked_add(1)
            .filter(|generation| *generation <= i64::MAX as u64)
            .ok_or(domain::TimelineError::Invalid(
                "selection generation overflow",
            ))?;
        let epochs = CharacterId::ALL
            .into_iter()
            .map(|character| {
                self.store
                    .context_epoch_at(self.branch, character, Some(source.sequence))
                    .map(|epoch| (character, epoch))
            })
            .collect::<Result<Vec<_>, _>>()?;

        #[cfg(feature = "sqlite-system")]
        let selection = if let Some(repository) = &mut self.selection_repository {
            match (player_recipient, admission) {
                (Some(_), Some(receipt)) => repository.fork_and_select_regenerate_input(receipt)?,
                (Some(character), None) => repository.fork_and_select_player_input(
                    self.branch,
                    expected_parent_head,
                    anchor,
                    character,
                    child,
                    expected,
                )?,
                (None, None) => repository.fork_and_select_checkpoint(
                    self.branch,
                    expected_parent_head,
                    anchor,
                    child,
                    expected,
                )?,
                (None, Some(_)) => {
                    return Err(domain::TimelineError::Invalid("invalid regenerate anchor"));
                }
            }
        } else {
            match (player_recipient, admission) {
                (Some(character), Some(receipt)) => {
                    self.store.fork_at_regenerate_input(
                        self.branch,
                        anchor,
                        character,
                        child,
                        receipt,
                    )?;
                }
                (Some(character), None) => {
                    self.store
                        .fork_at_player_input(self.branch, anchor, character, child)?;
                }
                (None, None) => {
                    self.store.fork(self.branch, anchor, child)?;
                }
                (None, Some(_)) => {
                    return Err(domain::TimelineError::Invalid("invalid regenerate anchor"));
                }
            };
            TimelineSelection {
                branch_id: child,
                generation: next_generation,
            }
        };
        #[cfg(not(feature = "sqlite-system"))]
        let selection = {
            match (player_recipient, admission) {
                (Some(character), Some(receipt)) => {
                    self.store.fork_at_regenerate_input(
                        self.branch,
                        anchor,
                        character,
                        child,
                        receipt,
                    )?;
                }
                (Some(character), None) => {
                    self.store
                        .fork_at_player_input(self.branch, anchor, character, child)?;
                }
                (None, None) => {
                    self.store.fork(self.branch, anchor, child)?;
                }
                (None, Some(_)) => {
                    return Err(domain::TimelineError::Invalid("invalid regenerate anchor"));
                }
            };
            TimelineSelection {
                branch_id: child,
                generation: next_generation,
            }
        };
        self.workspace.install_selection(selection);
        self.branch = child;
        for (character, epoch) in epochs {
            self.context_updates[&character].send_replace(epoch);
        }
        self.selection_updates.send_replace(selection);
        for character in CharacterId::ALL {
            self.notify_memory_changed(character);
        }
        Ok(selection)
    }

    #[cfg(test)]
    pub(crate) fn append_test_fact(
        &mut self,
        key: &str,
        draft: EventDraft,
    ) -> Result<(), domain::TimelineError> {
        let head = self.anchor().through;
        self.store
            .append(self.branch, head, key, json!({}), vec![draft])?;
        Ok(())
    }

    /// Apply expired, unprotected memories in one guarded Timeline transaction.
    /// The scheduler/caller supplies time and selection; no read-side mutation occurs.
    pub(crate) fn prepare_memory_maintenance(&mut self) -> Result<bool, domain::TimelineError> {
        #[cfg(feature = "sqlite-system")]
        if let Some(repo) = &self.selection_repository
            && repo.is_sandbox_view()
        {
            // The main registry already maintains the active sandbox.
            if let Err(error) = repo.unity_sandbox_write() {
                return match error {
                    domain::TimelineError::ConcurrentWrite | domain::TimelineError::Invalid(_) => {
                        Ok(false)
                    }
                    other => Err(other),
                };
            }
            self.refresh_persistent_timeline(None)?;
        }
        Ok(true)
    }

    #[cfg(test)]
    pub(crate) fn expire_character_memories(
        &mut self,
        expected: TimelineSelection,
        character: CharacterId,
        as_of_unix_ms: u64,
    ) -> Result<usize, domain::TimelineError> {
        self.assert_selection(expected)?;
        let head = self.anchor().through;
        let facts = self.store.world(self.branch)?;
        let memories =
            crate::timeline::character_projection::character_memories_at(&facts, character)?;
        self.commit_expirations(expected, head, character, as_of_unix_ms, &memories)
    }

    fn commit_expirations(
        &mut self,
        expected: TimelineSelection,
        head: u64,
        character: CharacterId,
        as_of_unix_ms: u64,
        memories: &crate::memory::CharacterMemories,
    ) -> Result<usize, domain::TimelineError> {
        let changes = memories.resolve_expirations(as_of_unix_ms);
        if changes.is_empty() {
            return Ok(0);
        }
        let count = changes.len();
        let mut drafts = Vec::with_capacity(count);
        for change in changes {
            let mut draft = EventDraft::new(EventKind::CharacterMemoryChanged);
            draft.actor = Some(character.to_string());
            draft.observers.insert(character);
            draft.payload.insert(
                "change".into(),
                serde_json::to_value(change)
                    .map_err(|_| domain::TimelineError::Invalid("invalid expiry change"))?,
            );
            drafts.push(draft);
        }
        self.store.append_guarded(
            self.branch,
            head,
            &format!("memory-expiry:{character}:{as_of_unix_ms}:{head}"),
            json!({"character": character.to_string(), "as_of_unix_ms": as_of_unix_ms}),
            drafts,
            AppendGuard {
                selection_generation: expected.generation,
                context: None,
                accepted_reply_revision: None,
            },
        )?;
        self.notify_memory_changed(character);
        Ok(count)
    }

    pub(crate) fn anchor(&self) -> ContextAnchor {
        ContextAnchor {
            branch_id: self.branch.0,
            through: self
                .store
                .branch(self.branch)
                .expect("owned branch exists")
                .head_sequence,
        }
    }

    pub(crate) fn capture_context(
        &self,
        character: CharacterId,
        position: ContextPosition,
    ) -> Result<TimelineContextSnapshot, ContextCaptureError> {
        let anchor = match position {
            ContextPosition::Latest => self.anchor(),
            ContextPosition::At(at) => at,
        };
        if anchor.branch_id != self.branch.0 {
            return Err(ContextCaptureError::Invalid(
                "generation context belongs to another timeline branch".into(),
            ));
        }
        self.read_context(character, anchor, true)
    }

    /// Read a saved branch without selecting it or changing pending generations.
    pub(crate) fn inspect_context_at(
        &self,
        character: CharacterId,
        at: ContextAnchor,
    ) -> Result<TimelineContextSnapshot, String> {
        self.read_context(character, at, false)
            .map_err(|error| error.to_string())
    }

    fn read_context_parts(
        &self,
        character: CharacterId,
        at: ContextAnchor,
        require_current_epoch: bool,
    ) -> Result<context_summary::IndexedContext, ContextCaptureError> {
        let invalid =
            |error: domain::TimelineError| ContextCaptureError::Invalid(error.to_string());
        let branch = self.inspection_branch(at).map_err(invalid)?;
        let mut cache = self.context_summaries.borrow_mut();
        #[cfg(feature = "sqlite-system")]
        let indexed = self
            .selection_repository
            .as_ref()
            .map(|repository| {
                repository.read_context(character, at, require_current_epoch, &mut cache)
            })
            .transpose()
            .map_err(invalid)?;
        #[cfg(not(feature = "sqlite-system"))]
        let indexed: Option<Option<context_summary::IndexedContext>> = None;
        let (read_version, summary, known) = if let Some(indexed) = indexed {
            indexed.ok_or(ContextCaptureError::StaleKnowledge)?
        } else {
            let epoch = self
                .store
                .context_epoch_at(branch, character, Some(at.through))
                .map_err(invalid)?;
            if require_current_epoch
                && epoch
                    != self
                        .store
                        .context_epoch(branch, character)
                        .map_err(invalid)?
            {
                return Err(ContextCaptureError::StaleKnowledge);
            }
            let read_version = ContextReadVersion::new(
                at,
                character,
                self.store.branch(branch).map_err(invalid)?.head_sequence,
                epoch,
                self.selection(),
                None,
            );
            let facts = self.read_prefix(at).map_err(invalid)?;
            let summary = cache
                .get_or_project(read_version, || {
                    ContextSummary::from_facts(character, at, &facts)
                })
                .map_err(invalid)?;
            (
                read_version,
                summary,
                domain::character_view(&facts, character),
            )
        };
        Ok((read_version, summary, known))
    }

    pub(crate) fn inspect_conversation_at(
        &self,
        character: CharacterId,
        at: ContextAnchor,
    ) -> Result<crate::timeline::CharacterConversationView, String> {
        #[cfg(feature = "sqlite-system")]
        if let Some(repository) = &self.selection_repository {
            self.inspection_branch(at)
                .map_err(|error| error.to_string())?;
            return repository
                .read_conversation_context(character, at, &mut self.context_summaries.borrow_mut())
                .map_err(|error| error.to_string());
        }
        let (_, summary, known) = self
            .read_context_parts(character, at, false)
            .map_err(|error| error.to_string())?;
        Ok(crate::timeline::CharacterConversationView {
            state: summary.state,
            visible_messages: domain::character_visible_message_ids(character, &known),
        })
    }

    fn read_context(
        &self,
        character: CharacterId,
        at: ContextAnchor,
        require_current_epoch: bool,
    ) -> Result<TimelineContextSnapshot, ContextCaptureError> {
        let (read_version, summary, known) =
            self.read_context_parts(character, at, require_current_epoch)?;
        let branch = BranchId(at.branch_id);
        // The live Unity context renders these observations once. Keep the
        // full journal for inspection without replaying it as prompt history.
        let view = MitaView::project(
            branch,
            at.through,
            character,
            known.iter().filter(|item| {
                !require_current_epoch || !ingress::is_unity_runtime(&item.fact.draft)
            }),
        );
        let ContextSummary {
            state,
            accepted_state_changes,
            working_state,
            variables,
            memories,
            game,
            game_token,
        } = summary;
        Ok(TimelineContextSnapshot {
            read_version,
            accepted_state_changes,
            variables,
            game,
            game_token,
            view,
            state,
            working_state,
            memories,
            known,
        })
    }

    pub(crate) fn game_at(
        &self,
        character: CharacterId,
        at: ContextAnchor,
    ) -> Result<(crate::games::GameSlot, Option<EventId>), String> {
        let facts = self.read_prefix(at).map_err(|error| error.to_string())?;
        Self::game_from_facts(character, at, &facts)
    }

    fn game_from_facts(
        character: CharacterId,
        at: ContextAnchor,
        facts: &[domain::TimelineFact],
    ) -> Result<(crate::games::GameSlot, Option<EventId>), String> {
        let mut game = crate::games::GameSlot::default();
        let mut token = None;
        for fact in facts.iter().rev() {
            if fact.draft.kind == EventKind::GameStateCaptured
                && fact.draft.actor.as_deref() == Some(character.to_string().as_str())
            {
                game = serde_json::from_value(fact.draft.payload["game_state"].clone())
                    .map_err(|error| format!("invalid canonical game: {error}"))?;
                game.validate().map_err(str::to_owned)?;
                token = Some(fact.draft.id);
                break;
            }
        }
        game.bind_branch(BranchId(at.branch_id));
        Ok((game, token))
    }

    fn game_state_draft(
        character: CharacterId,
        game: crate::games::GameSlot,
    ) -> Result<EventDraft, domain::TimelineError> {
        game.validate().map_err(domain::TimelineError::Invalid)?;
        let mut draft = EventDraft::new(EventKind::GameStateCaptured);
        draft.actor = Some(character.to_string());
        draft.observers.insert(character);
        draft.payload.insert(
            "game_state".into(),
            serde_json::to_value(game)
                .map_err(|_| domain::TimelineError::Invalid("invalid game state"))?,
        );
        Ok(draft)
    }

    pub(crate) fn character_debug_variables(
        &self,
        character: CharacterId,
    ) -> Result<std::collections::BTreeMap<String, serde_json::Value>, domain::TimelineError> {
        let facts = self.read_prefix(self.anchor())?;
        let state = crate::timeline::character_projection::character_state(&facts, character)?;
        let mut variables = std::collections::BTreeMap::from([
            ("attitude".into(), json!(state.attitude)),
            ("boredom".into(), json!(state.boredom)),
            ("stress".into(), json!(state.stress)),
            ("ACCEPTED_REPLIES".into(), json!(state.accepted_replies)),
        ]);
        variables.extend(
            crate::timeline::character_projection::character_variables_at(&facts, character)?,
        );
        Ok(variables)
    }

    pub(crate) fn character_state_at(
        &self,
        character: CharacterId,
        at: ContextAnchor,
    ) -> Result<crate::character_state::CharacterState, domain::TimelineError> {
        crate::timeline::character_projection::character_state(&self.read_prefix(at)?, character)
    }

    pub(crate) fn read_prefix(
        &self,
        at: ContextAnchor,
    ) -> Result<Vec<domain::TimelineFact>, domain::TimelineError> {
        let branch = self.inspection_branch(at)?;
        self.store
            .read(branch, 0, Some(at.through), i64::MAX as usize, None)
    }

    pub(crate) fn read_projection_prefix(
        &self,
        at: ContextAnchor,
        previous: Option<prefix::CommittedPrefix>,
    ) -> Result<prefix::ProjectionPrefixRead, domain::TimelineError> {
        #[cfg(feature = "sqlite-system")]
        if let Some(repository) = &self.selection_repository {
            return repository.read_projection_prefix(self.session, at, previous);
        }
        let branch = self.inspection_branch(at)?;
        prefix::read_projection_prefix(self.session, at, previous, |after, through, limit| {
            self.store.read(branch, after, Some(through), limit, None)
        })
    }

    pub(crate) fn reminder_facts_at(
        &self,
        at: ContextAnchor,
    ) -> Result<Vec<domain::TimelineFact>, domain::TimelineError> {
        self.read_prefix(at)
    }

    /// Facts of the selected branch that can carry reminder state. Unselected
    /// branches stay untouched, so their pending deliveries are never lost.
    pub(crate) fn reminder_facts(
        &self,
        selection: crate::timeline::selection::TimelineSelection,
    ) -> Result<Vec<domain::TimelineFact>, domain::TimelineError> {
        self.assert_selection(selection)?;
        self.read_prefix(self.anchor())
    }

    /// Head and facts of one branch in the active session, read as a single
    /// consistent prefix so a delivery guard and its append can use one CAS.
    pub(crate) fn reminder_snapshot_on(
        &self,
        branch: BranchId,
    ) -> Result<(u64, Vec<domain::TimelineFact>), domain::TimelineError> {
        if self.store.branch(branch)?.session_id != self.session {
            return Err(domain::TimelineError::Invalid(
                "branch belongs to another session",
            ));
        }
        let head = self.store.branch(branch)?.head_sequence;
        let facts = self
            .store
            .read(branch, 0, Some(head), i64::MAX as usize, None)?;
        Ok((head, facts))
    }

    /// Append a delivery transition to the branch that owns the fired
    /// occurrence, even when another branch is selected. Only the three
    /// delivery transition kinds are accepted; this is not a general write
    /// bypass. The caller supplies the head it validated against, so a stale
    /// settlement is rejected instead of being re-read and applied blindly.
    pub(crate) fn append_delivery_transition(
        &mut self,
        branch: BranchId,
        expected_head: u64,
        key: &str,
        draft: domain::EventDraft,
    ) -> Result<Vec<domain::TimelineFact>, domain::TimelineError> {
        if !matches!(
            draft.kind,
            domain::EventKind::ReminderDeliverySettled
                | domain::EventKind::ReminderDeliveryFailed
                | domain::EventKind::ReminderDeliveryRetried
        ) {
            return Err(domain::TimelineError::Invalid(
                "only delivery transitions may target another branch",
            ));
        }
        if self.store.branch(branch)?.session_id != self.session {
            return Err(domain::TimelineError::Invalid(
                "branch belongs to another session",
            ));
        }
        self.store
            .append(branch, expected_head, key, json!({}), vec![draft])
    }

    pub(crate) fn append_reminder_facts(
        &mut self,
        expected: TimelineSelection,
        expected_head: u64,
        key: &str,
        drafts: Vec<domain::EventDraft>,
    ) -> Result<Vec<domain::TimelineFact>, domain::TimelineError> {
        if self.selection() != expected {
            return Err(domain::TimelineError::ConcurrentWrite);
        }
        self.store.append_guarded(
            self.branch,
            expected_head,
            key,
            json!({}),
            drafts,
            AppendGuard {
                selection_generation: expected.generation,
                context: None,
                accepted_reply_revision: None,
            },
        )
    }

    fn inspection_branch(&self, at: ContextAnchor) -> Result<BranchId, domain::TimelineError> {
        let branch = BranchId(at.branch_id);
        let active_session = self.session;
        let info = self.store.branch(branch)?;
        if info.session_id != active_session {
            return Err(domain::TimelineError::Invalid(
                "context belongs to another session",
            ));
        }
        if at.through > info.head_sequence {
            return Err(domain::TimelineError::Invalid(
                "context position exceeds branch head",
            ));
        }
        Ok(branch)
    }

    /// Count accepted replies in canonical history, independent of what the
    /// character currently remembers or what the UI projection hides.
    /// The value is branch-prefix scoped and survives context resets and reopen.
    #[cfg(test)]
    pub(crate) fn accepted_replies_at(
        &self,
        character: CharacterId,
        at: ContextAnchor,
    ) -> Result<u64, domain::TimelineError> {
        let branch = self.inspection_branch(at)?;
        let facts = self.store.world(branch)?;
        domain::accepted_reply_count(
            facts.iter().take_while(|fact| fact.sequence <= at.through),
            character,
        )
    }

    #[cfg(all(test, feature = "sqlite-system"))]
    pub(crate) fn character_behavior_at(
        &self,
        character: CharacterId,
        at: ContextAnchor,
    ) -> Result<CharacterBehavior, domain::TimelineError> {
        crate::timeline::character_projection::character_behavior_at(
            &self.read_prefix(at)?,
            character,
        )
    }

    #[cfg(all(test, feature = "sqlite-system"))]
    pub(crate) fn character_working_state_at(
        &self,
        character: CharacterId,
        at: ContextAnchor,
    ) -> Result<CharacterWorkingState, domain::TimelineError> {
        crate::timeline::character_projection::character_working_state_at(
            &self.read_prefix(at)?,
            character,
        )
    }

    #[cfg(all(test, feature = "sqlite-system"))]
    pub(crate) fn character_memories_at(
        &self,
        character: CharacterId,
        at: ContextAnchor,
    ) -> Result<CharacterMemories, domain::TimelineError> {
        crate::timeline::character_projection::character_memories_at(
            &self.read_prefix(at)?,
            character,
        )
    }

    /// Find only a committed character reply in an immutable branch prefix.
    /// Unanswered/cancelled/unfinished requests are intentionally indistinguishable.
    pub(crate) fn accepted_reply_at(
        &self,
        character: CharacterId,
        request: RequestId,
        at: ContextAnchor,
    ) -> Result<Option<domain::TimelineFact>, domain::TimelineError> {
        let branch = self.inspection_branch(at)?;
        self.store
            .accepted_reply_at(branch, character, request.0, Some(at.through))
    }

    /// Read-only evidence of ingress, proactive dispatch or committed reply.
    /// It does not recover the process-local request state or replay work.
    pub(crate) fn request_evidence_at(
        &self,
        character: CharacterId,
        request: RequestId,
        at: ContextAnchor,
    ) -> Result<domain::RequestEvidence, domain::TimelineError> {
        let branch = self.inspection_branch(at)?;
        self.store
            .request_evidence_at(branch, character, request.0, Some(at.through))
    }

    /// Recover the request associated with an input identity retained before
    /// submitting it, without resurrecting process-local execution.
    pub(crate) fn request_evidence_for_input_at(
        &self,
        character: CharacterId,
        input: EventId,
        at: ContextAnchor,
    ) -> Result<Option<(RequestId, domain::RequestEvidence)>, domain::TimelineError> {
        let branch = self.inspection_branch(at)?;
        self.store
            .request_evidence_for_input_at(branch, character, input, Some(at.through))
            .map(|value| value.map(|(request, evidence)| (RequestId(request), evidence)))
    }

    pub(crate) fn reaction_cause_at(
        &self,
        character: CharacterId,
        intent: TurnIntent,
        at: ContextAnchor,
    ) -> Result<Option<domain::TimelineFact>, domain::TimelineError> {
        let target = match intent {
            TurnIntent::React(target) | TurnIntent::Reply(target) => target,
            TurnIntent::Initiate => return Ok(None),
        };
        if at.branch_id != self.branch.0 {
            return Err(domain::TimelineError::Invalid(
                "reaction context branch mismatch",
            ));
        }
        let fact = self.store.event(self.branch, target)?;
        if matches!(intent, TurnIntent::Reply(_)) && !fact.draft.kind.is_message() {
            return Err(domain::TimelineError::Invalid(
                "reply target must be a conversation message",
            ));
        }
        if fact.sequence > at.through
            || !self
                .store
                .knows(self.branch, character, target, Some(at.through))?
        {
            return Err(domain::TimelineError::Invalid(
                "reaction cause was not known at captured context",
            ));
        }
        Ok(Some(fact))
    }

    #[cfg(test)]
    pub(crate) fn knows_event_at(
        &self,
        character: CharacterId,
        event: EventId,
        through: Option<u64>,
    ) -> Result<bool, domain::TimelineError> {
        self.store.knows(self.branch, character, event, through)
    }

    pub(crate) fn observe(
        &mut self,
        character: CharacterId,
        id: EventId,
        text: Arc<str>,
    ) -> Result<EventId, String> {
        let mut draft = make_draft(id, EventKind::CharacterObservation, character, text, None);
        draft.actor = Some(character.to_string());
        self.commit(format!("observe:{}", id.0), draft, None, None)
            .map_err(|error| error.to_string())?;
        Ok(id)
    }

    pub(crate) fn at_event(&self, id: EventId) -> Option<ContextAnchor> {
        self.store
            .event(self.branch, id)
            .ok()
            .map(|event| ContextAnchor {
                branch_id: self.branch.0,
                through: event.sequence,
            })
    }

    pub(crate) fn ingest_semantic_events(
        &mut self,
        expected: TimelineSelection,
        batch: ingress::SemanticBatch,
    ) -> Result<Vec<domain::TimelineFact>, domain::TimelineError> {
        self.assert_selection(expected)?;
        let head = self.anchor().through;
        ingress::append_semantic_batch(
            self.store.as_mut(),
            self.branch,
            head,
            AppendGuard {
                selection_generation: expected.generation,
                context: None,
                accepted_reply_revision: None,
            },
            batch,
        )
    }

    /// Commit a shared conversation message once for all its witnesses.
    /// The message is independent of LLM admission and never starts generation.
    pub(crate) fn publish_conversation_message(
        &mut self,
        expected: TimelineSelection,
        message: conversation::ConversationMessage,
    ) -> Result<domain::TimelineFact, domain::TimelineError> {
        self.assert_selection(expected)?;
        let head = self.anchor().through;
        conversation::append_conversation_message(
            self.store.as_mut(),
            self.branch,
            head,
            AppendGuard {
                selection_generation: expected.generation,
                context: None,
                accepted_reply_revision: None,
            },
            message,
        )
    }

    /// Edit, hide, or restore the current character's visible conversation view.
    /// Changes are immutable facts and never modify another character's history.
    pub(crate) fn change_message(
        &mut self,
        expected: TimelineSelection,
        character: CharacterId,
        operation: EventId,
        action: MessageAction,
    ) -> Result<domain::TimelineFact, domain::TimelineError> {
        self.change_message_for(expected, [character], operation, action)
    }

    pub(crate) fn change_message_for(
        &mut self,
        expected: TimelineSelection,
        observers: impl IntoIterator<Item = CharacterId>,
        operation: EventId,
        action: MessageAction,
    ) -> Result<domain::TimelineFact, domain::TimelineError> {
        self.assert_selection(expected)?;
        self.assert_sandbox_write()?;
        let observers: std::collections::BTreeSet<_> = observers.into_iter().collect();
        let character = *observers.first().ok_or(domain::TimelineError::Invalid(
            "message action requires observers",
        ))?;
        let mut draft = action.into_draft(operation, character);
        draft.observers = observers;
        let facts = self.store.append_sandbox(
            self.branch,
            self.anchor().through,
            &format!("message-action:{}", operation.0),
            json!({"character": character.to_string()}),
            vec![draft],
            AppendGuard {
                selection_generation: expected.generation,
                context: None,
                accepted_reply_revision: None,
            },
        )?;
        facts
            .into_iter()
            .next()
            .ok_or(domain::TimelineError::Invalid(
                "message action must commit one fact",
            ))
    }

    pub(crate) fn publish_player_message(
        &mut self,
        character: CharacterId,
        id: EventId,
        text: Arc<str>,
    ) -> Result<(), String> {
        self.write_player_message(
            character,
            id,
            text,
            None,
            ConversationAudience::player_to(character),
        )
    }

    fn write_player_message(
        &mut self,
        character: CharacterId,
        id: EventId,
        text: Arc<str>,
        request: Option<RequestId>,
        audience: ConversationAudience,
    ) -> Result<(), String> {
        let mut message = ConversationMessage::new(
            id.0.to_string(),
            ConversationSpeaker::Player,
            json!(text.as_ref()),
            [character],
        );
        message.id = id;
        message.request_id = request;
        message.audience = audience;
        let draft = message.into_draft().map_err(|error| error.to_string())?;
        let operation_key = request.map_or_else(
            || format!("message:{}", id.0),
            |request| format!("input:{}", request.0),
        );
        self.commit(operation_key, draft, None, None)
            .map_err(|error| error.to_string())
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn append_reply(
        &mut self,
        reply: GeneratedReply,
    ) -> Result<EventId, domain::TimelineError> {
        let commit = ReplyCommit {
            game: None,
            expected_head: self.anchor().through,
        };
        self.append_reply_tracked(reply, commit, &[])
            .map(|accepted| accepted.message)
    }

    pub(crate) fn append_reply_tracked(
        &mut self,
        reply: GeneratedReply,
        commit: ReplyCommit,
        retrieved_facts: &[domain::MemoryId],
    ) -> Result<AcceptedReplyEvents, domain::TimelineError> {
        let GeneratedReply {
            request,
            intent,
            turn,
            expected_revision,
            content,
            audience,
            effects,
        } = reply;
        let character = turn.character;
        self.assert_turn(turn)?;
        match self.same_branch_regenerate_receipt(turn.selection.branch_id, request) {
            Ok((receipt, _)) => {
                if receipt.character != character
                    || !matches!(intent, TurnIntent::Reply(id) if id == receipt.original_input)
                    || receipt.selection_generation != turn.selection.generation
                {
                    return Err(domain::TimelineError::ConcurrentWrite);
                }
            }
            Err(domain::TimelineError::NotFound) => {}
            Err(error) => return Err(error),
        }
        // The durable fork receipt is authoritative for the new RequestId.
        // Validate before constructing any reply/effect drafts and before the
        // guarded append, so an unrelated callback cannot use that identity.
        if self.store.branch(self.branch)?.parent.is_some()
            && let Some(admitted) = self.regenerate_admission_receipt(self.branch)?
            && admitted.request == request
        {
            if intent != TurnIntent::Reply(admitted.original_input)
                || character != admitted.character
                || turn.selection.branch_id != admitted.child_branch
            {
                return Err(domain::TimelineError::Invalid(
                    "regenerate acceptance violates durable admission",
                ));
            }
            if self
                .store
                .accepted_reply_at(self.branch, character, request.0, None)?
                .is_some()
            {
                return Err(domain::TimelineError::Conflict);
            }
        }
        let context = ContextAnchor {
            branch_id: turn.selection.branch_id.0,
            through: turn.context_head,
        };
        if context.branch_id != self.branch.0 || context.through > self.anchor().through {
            return Err(domain::TimelineError::Invalid(
                "context does not belong to the active timeline",
            ));
        }
        let cause = match intent {
            TurnIntent::Reply(id) | TurnIntent::React(id) => {
                if turn.trigger != Some(id) {
                    return Err(domain::TimelineError::Invalid(
                        "generation cause does not match the captured turn",
                    ));
                }
                let fact = self.store.event(self.branch, id)?;
                if matches!(intent, TurnIntent::Reply(_)) && !fact.draft.kind.is_message() {
                    return Err(domain::TimelineError::Invalid(
                        "reply target must be a message",
                    ));
                }
                if fact.sequence > context.through
                    || !self.store.knows(self.branch, character, id, None)?
                {
                    return Err(domain::TimelineError::ConcurrentWrite);
                }
                Some(id)
            }
            TurnIntent::Initiate => {
                if turn.trigger.is_some() {
                    return Err(domain::TimelineError::Invalid(
                        "initiate must not have an event trigger",
                    ));
                }
                None
            }
        };
        let id = EventId::new();
        let mut message = ConversationMessage::new(
            id.0.to_string(),
            ConversationSpeaker::Character(character),
            content,
            [],
        );
        message.id = id;
        message.audience = audience;
        message.request_id = Some(request);
        message.context = Some(context);
        if let Some(cause) = cause {
            let relation = match intent {
                TurnIntent::Reply(_) => {
                    message.reply_to = Some(cause);
                    CausalRelation::ReplyTo
                }
                TurnIntent::React(_) => CausalRelation::ReactTo,
                TurnIntent::Initiate => unreachable!(),
            };
            message.links.push(CausalLink {
                relation,
                event_id: cause,
            });
        }
        let mut draft = message.into_draft()?;
        if !retrieved_facts.is_empty() {
            draft
                .payload
                .insert("retrieved_facts".into(), serde_json::json!(retrieved_facts));
        }
        let mut drafts = vec![draft];
        let mut changes_memory = false;
        let occurred_at = crate::reminder_contract::UtcInstant::from_unix_micros(
            i64::try_from(drafts[0].occurred_at_unix_ms)
                .ok()
                .and_then(|time| time.checked_mul(1000))
                .ok_or(domain::TimelineError::Invalid(
                    "reply timestamp out of reminder range",
                ))?,
        );
        for effect in effects {
            match effect {
                AppliedEffect::ImageDescribed(target, text) => {
                    let mut revision = MessageAction::Revise {
                        target: target.event,
                        changes: target.revision(text),
                    }
                    .into_draft(EventId::new(), character);
                    revision.links.push(CausalLink {
                        relation: CausalRelation::CausedBy,
                        event_id: id,
                    });
                    drafts.push(revision);
                }
                AppliedEffect::CharacterStateChanged(behavior) => {
                    if ![behavior.attitude, behavior.boredom, behavior.stress]
                        .iter()
                        .all(|value| value.is_finite() && (0.0..=100.0).contains(value))
                    {
                        return Err(domain::TimelineError::Invalid("invalid character state"));
                    }
                    let mut change = EventDraft::new(EventKind::CharacterStateChanged);
                    change.actor = Some(character.to_string());
                    change.observers.insert(character);
                    change.links.push(CausalLink {
                        relation: CausalRelation::CausedBy,
                        event_id: id,
                    });
                    change.payload.insert(
                        "state".into(),
                        serde_json::to_value(behavior).map_err(|_| {
                            domain::TimelineError::Invalid("invalid character state")
                        })?,
                    );
                    drafts.push(change);
                }
                AppliedEffect::CharacterMemoryChanged(memory_change) => {
                    changes_memory = true;
                    let mut memory = EventDraft::new(EventKind::CharacterMemoryChanged);
                    memory.actor = Some(character.to_string());
                    memory.observers.insert(character);
                    memory.links.push(CausalLink {
                        relation: CausalRelation::CausedBy,
                        event_id: id,
                    });
                    memory.payload.insert(
                        "change".into(),
                        serde_json::to_value(memory_change)
                            .map_err(|_| domain::TimelineError::Invalid("invalid memory change"))?,
                    );
                    drafts.push(memory);
                }
                AppliedEffect::CharacterVariablesChanged(vars) => {
                    let mut change = EventDraft::new(EventKind::CharacterVariablesChanged);
                    change.actor = Some(character.to_string());
                    change.observers.insert(character);
                    change.links.push(CausalLink {
                        relation: CausalRelation::CausedBy,
                        event_id: id,
                    });
                    change.payload.insert(
                        "variables".into(),
                        serde_json::to_value(vars).map_err(|_| {
                            domain::TimelineError::Invalid("invalid character variables")
                        })?,
                    );
                    drafts.push(change);
                }
                AppliedEffect::RelationshipChanged(change) => {
                    let Some(cause) = cause else {
                        return Err(domain::TimelineError::Invalid(
                            "relationship requires player input",
                        ));
                    };
                    if !matches!(intent, TurnIntent::Reply(_))
                        || self.store.event(self.branch, cause)?.draft.kind
                            != EventKind::PlayerMessage
                    {
                        return Err(domain::TimelineError::Invalid(
                            "invalid player relationship cause",
                        ));
                    }
                    drafts.push(change.draft(turn, id)?);
                }
                AppliedEffect::CharacterWorkingStateReplaced(state) => {
                    if !state.is_valid() {
                        return Err(domain::TimelineError::Invalid("invalid working state"));
                    }
                    let mut handoff = EventDraft::new(EventKind::CharacterWorkingStateReplaced);
                    handoff.actor = Some(character.to_string());
                    handoff.observers.insert(character);
                    handoff.links.push(CausalLink {
                        relation: CausalRelation::CausedBy,
                        event_id: id,
                    });
                    handoff.payload.insert(
                        "working_state".into(),
                        serde_json::to_value(state)
                            .map_err(|_| domain::TimelineError::Invalid("invalid working state"))?,
                    );
                    drafts.push(handoff);
                }
                AppliedEffect::GameAdvanced(fact) => {
                    let mut game = EventDraft::new(Self::game_event_kind(&fact));
                    game.actor = Some(character.to_string());
                    game.observers.insert(character);
                    game.links.push(CausalLink {
                        relation: CausalRelation::CausedBy,
                        event_id: id,
                    });
                    for (key, value) in fact.payload() {
                        game.payload.insert(key, value);
                    }
                    drafts.push(game);
                }
                AppliedEffect::ReminderChanged(change) => {
                    let reminder = self::reminder::change_draft(&change, Some(id), occurred_at)
                        .map_err(|_| domain::TimelineError::Invalid("invalid reminder change"))?;
                    drafts.push(reminder);
                }
                AppliedEffect::ReminderToolResult(content) => {
                    let result = self::reminder::tool_result_draft(
                        character,
                        &content,
                        Some(id),
                        occurred_at,
                    )
                    .map_err(|_| domain::TimelineError::Invalid("invalid reminder tool result"))?;
                    drafts.push(result);
                }
            }
        }
        let expected_head = commit.expected_head;
        if let Some(mut game) = commit.game {
            for draft in &drafts {
                if matches!(
                    draft.kind,
                    EventKind::GameStarted | EventKind::GameAction | EventKind::GameEnded
                ) {
                    game.record_event(draft.id);
                }
            }
            drafts.push(Self::game_state_draft(character, game)?);
        }
        let game_events = drafts
            .iter()
            .filter(|draft| {
                matches!(
                    draft.kind,
                    EventKind::GameStarted | EventKind::GameAction | EventKind::GameEnded
                )
            })
            .map(|draft| draft.id)
            .collect();
        let selected = self.selection();
        self.store.append_guarded(
            self.branch,
            expected_head,
            &format!("reply:{}", request.0),
            json!({}),
            drafts,
            AppendGuard {
                selection_generation: selected.generation,
                context: Some((turn.character, turn.context_epoch, turn.trigger)),
                accepted_reply_revision: Some((character, expected_revision)),
            },
        )?;
        if changes_memory {
            self.notify_memory_changed(character);
        }
        Ok(AcceptedReplyEvents {
            message: id,
            game: game_events,
        })
    }

    fn game_event_kind(fact: &crate::games::GameFact) -> EventKind {
        use crate::games::GameFact;

        match fact {
            GameFact::Started { .. } | GameFact::ChessStarted { .. } => EventKind::GameStarted,
            GameFact::PhaseChanged { .. } | GameFact::Shot { .. } | GameFact::ChessMoved { .. } => {
                EventKind::GameAction
            }
            GameFact::Ended { .. } | GameFact::ChessEnded { .. } => EventKind::GameEnded,
        }
    }

    /// Commit an owner command and its private state in one guarded batch.
    pub(crate) fn append_game_facts(
        &mut self,
        character: CharacterId,
        facts: &[crate::games::GameFact],
        state: &mut crate::games::GameSlot,
        expected_head: u64,
    ) -> Result<Vec<EventId>, domain::TimelineError> {
        let selected = self.selection();
        let mut drafts = Vec::with_capacity(facts.len());
        for fact in facts {
            let mut draft = EventDraft::new(Self::game_event_kind(fact));
            draft.actor = Some(character.to_string());
            draft.observers.insert(character);
            for (key, value) in fact.payload() {
                draft.payload.insert(key, value);
            }
            drafts.push(draft);
        }
        let ids: Vec<_> = drafts.iter().map(|draft| draft.id).collect();
        for id in &ids {
            state.record_event(*id);
        }
        drafts.push(Self::game_state_draft(character, state.clone())?);
        let key = format!("game:{character}:{}", uuid::Uuid::new_v4());
        self.store.append_guarded(
            self.branch,
            expected_head,
            &key,
            json!({}),
            drafts,
            AppendGuard {
                selection_generation: selected.generation,
                context: None,
                accepted_reply_revision: None,
            },
        )?;
        Ok(ids)
    }

    pub(crate) fn events(&self) -> Vec<TimelineEvent> {
        self.store
            .world(self.branch)
            .expect("owned branch exists")
            .iter()
            .filter_map(|fact| {
                fact.draft
                    .observers
                    .iter()
                    .next()
                    .and_then(|&character| legacy_event(fact, character))
            })
            .collect()
    }

    fn commit(
        &mut self,
        operation_key: String,
        draft: EventDraft,
        turn: Option<TimelineTurn>,
        accepted_reply_revision: Option<(CharacterId, u64)>,
    ) -> Result<(), domain::TimelineError> {
        let current = self.selection();
        if turn.is_some_and(|turn| turn.selection != current) {
            return Err(domain::TimelineError::ConcurrentWrite);
        }
        let guard = AppendGuard {
            selection_generation: current.generation,
            context: turn.map(|turn| (turn.character, turn.context_epoch, turn.trigger)),
            accepted_reply_revision,
        };
        let head = self.anchor().through;
        self.store.append_guarded(
            self.branch,
            head,
            &operation_key,
            json!({}),
            vec![draft],
            guard,
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod inspection_tests;
#[cfg(test)]
mod message_action_tests;

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::*;

    #[test]
    fn transient_commit_observation_follows_new_facts_not_replay_or_detached_clone() {
        let mut timeline = SessionTimeline::new();
        let mut updates = timeline.observe_commits();
        let branch = timeline.branch;
        let draft = EventDraft::new(EventKind::UnityEvent);
        assert!(!updates.has_changed().unwrap());
        timeline
            .store
            .append(branch, 0, "first", json!({}), vec![draft.clone()])
            .unwrap();
        assert!(updates.has_changed().unwrap());
        updates.borrow_and_update();
        assert_eq!(timeline.anchor().through, 1);
        timeline
            .store
            .append(branch, 0, "first", json!({}), vec![draft.clone()])
            .unwrap();
        assert!(!updates.has_changed().unwrap());
        assert!(
            timeline
                .store
                .append(
                    branch,
                    0,
                    "stale",
                    json!({}),
                    vec![EventDraft::new(EventKind::UnityEvent)]
                )
                .is_err()
        );
        assert!(!updates.has_changed().unwrap());

        let mut store = TimelineStore::new();
        store.create_session(SessionId::new(), branch).unwrap();
        store.attach_commit_observer(timeline.commit_updates.clone());
        let mut detached = store.clone();
        detached
            .append(branch, 0, "detached", json!({}), vec![draft])
            .unwrap();
        assert!(!updates.has_changed().unwrap());
    }

    #[cfg(feature = "sqlite-system")]
    #[test]
    fn persistent_commit_observation_reconciles_independent_writer() {
        let database = std::env::temp_dir().join(format!(
            "neuromita-commit-observation-{}.db",
            Uuid::new_v4()
        ));
        let mut timeline = SessionTimeline::from_config(TimelineConfig::Persistent {
            database: database.clone(),
        })
        .unwrap();
        let initial = timeline.refresh_persistent_timeline(None).unwrap().unwrap();
        let mut updates = timeline.observe_commits();
        let branch = timeline.branch;
        let mut foreign = storage::SqliteTimelineRepository::open(&database).unwrap();
        foreign
            .append(
                branch,
                0,
                "foreign",
                json!({}),
                vec![EventDraft::new(EventKind::UnityEvent)],
            )
            .unwrap();
        assert!(!updates.has_changed().unwrap());
        let observed = timeline
            .refresh_persistent_timeline(Some((initial.selection, initial.revision)))
            .unwrap()
            .unwrap();
        assert_eq!(timeline.anchor().through, 1);
        assert!(updates.has_changed().unwrap());
        updates.borrow_and_update();
        assert!(
            timeline
                .refresh_persistent_timeline(Some((observed.selection, observed.revision)))
                .unwrap()
                .is_none()
        );
        assert!(!updates.has_changed().unwrap());
        timeline
            .publish_player_message(CharacterId::Crazy, EventId::new(), Arc::from("local"))
            .unwrap();
        assert!(updates.has_changed().unwrap());
        assert_eq!(timeline.anchor().through, 2);
        drop(foreign);
        drop(timeline);
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{}", database.display(), suffix));
        }
    }

    #[test]
    fn pending_history_ignores_only_unwitnessed_independent_appends() {
        let mut timeline = SessionTimeline::new();
        let turn = timeline.current_primary_turn(CharacterId::Crazy).unwrap();
        let private = EventId::new();
        timeline
            .publish_player_message(CharacterId::Kind, private, Arc::from("private"))
            .unwrap();
        assert!(
            timeline
                .history_unchanged_for(turn, timeline.anchor())
                .unwrap()
        );
        let shared = ConversationMessage::new(
            "shared",
            ConversationSpeaker::Character(CharacterId::Kind),
            json!("heard"),
            [CharacterId::Crazy],
        );
        timeline
            .publish_conversation_message(timeline.selection(), shared)
            .unwrap();
        assert!(
            !timeline
                .history_unchanged_for(turn, timeline.anchor())
                .unwrap()
        );
        let after_shared = timeline.current_primary_turn(CharacterId::Crazy).unwrap();
        let mut reset = EventDraft::new(EventKind::CharacterContextReset);
        reset.observers.insert(CharacterId::Kind);
        timeline.append_test_fact("reset", reset).unwrap();
        assert!(
            !timeline
                .history_unchanged_for(after_shared, timeline.anchor())
                .unwrap()
        );
    }

    #[test]
    fn transient_checkpoint_fork_preserves_original_and_excludes_downstream_reset() {
        let mut timeline = SessionTimeline::new();
        let parent = timeline.branch;
        let expected = timeline.selection();
        let original = EventId::new();
        timeline
            .publish_player_message(
                CharacterId::Crazy,
                original,
                Arc::from("with original media id"),
            )
            .unwrap();
        let mut marker = EventDraft::new(EventKind::Checkpoint);
        marker.payload.insert("snapshot".into(), json!({}));
        let checkpoint_id = marker.id;
        timeline.append_test_fact("mark", marker).unwrap();
        let mut reset = EventDraft::new(EventKind::CharacterContextReset);
        reset.observers.insert(CharacterId::Crazy);
        timeline.append_test_fact("reset", reset).unwrap();
        assert_eq!(
            timeline.store.context_epoch(parent, CharacterId::Crazy),
            Ok(3)
        );
        let child = BranchId::new();
        let selection = timeline
            .fork_and_select_checkpoint(checkpoint_id, child, expected, 3)
            .unwrap();
        assert_eq!(selection.branch_id, child);
        assert_eq!(selection.generation, expected.generation + 1);
        assert_eq!(timeline.anchor().through, 3);
        assert_eq!(timeline.store.world(parent).unwrap().len(), 3);
        assert_eq!(timeline.store.world(child).unwrap().len(), 3);
        assert_eq!(
            timeline.store.event(child, original).unwrap().draft.id,
            original
        );
        assert_eq!(
            timeline
                .store
                .knows(child, CharacterId::Crazy, original, None),
            Ok(true)
        );
        assert_eq!(
            timeline
                .store
                .knows(child, CharacterId::Kind, original, None),
            Ok(false)
        );
        assert_eq!(
            timeline.store.context_epoch(child, CharacterId::Crazy),
            Ok(0)
        );
        let another = BranchId::new();
        assert_eq!(
            timeline.fork_and_select_checkpoint(checkpoint_id, another, expected, 3),
            Err(domain::TimelineError::ConcurrentWrite)
        );
        assert_eq!(
            timeline.store.branch(another),
            Err(domain::TimelineError::NotFound)
        );
    }

    #[cfg(feature = "sqlite-system")]
    #[test]
    fn persistent_checkpoint_fork_is_restored_as_selected_after_reopen() {
        let path = std::env::temp_dir().join(format!("neuromita-b58-fork-{}.db", Uuid::new_v4()));
        let session = SessionId::new();
        let parent = BranchId::new();
        let mut timeline = SessionTimeline::from_config(TimelineConfig::Sqlite {
            database: path.clone(),
            session,
            root: parent,
        })
        .unwrap();
        let expected = timeline.selection();
        let original = EventId::new();
        timeline
            .publish_player_message(CharacterId::Crazy, original, Arc::from("original"))
            .unwrap();
        let mut marker = EventDraft::new(EventKind::Checkpoint);
        marker.payload.insert("snapshot".into(), json!({}));
        let checkpoint_id = marker.id;
        timeline.append_test_fact("mark", marker).unwrap();
        let child = BranchId::new();
        let selection = timeline
            .fork_and_select_checkpoint(checkpoint_id, child, expected, 2)
            .unwrap();
        drop(timeline);
        let reopened = SessionTimeline::from_config(TimelineConfig::Sqlite {
            database: path.clone(),
            session,
            root: parent,
        })
        .unwrap();
        assert_eq!(reopened.selection(), selection);
        assert_eq!(reopened.anchor().through, 3);
        assert_eq!(
            reopened.store.event(child, original).unwrap().draft.id,
            original
        );
        drop(reopened);
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{}", path.display(), suffix));
        }
    }

    #[test]
    fn recovery_uses_the_reply_branch_and_only_its_committed_changes() {
        let mut timeline = SessionTimeline::new();
        let selection = timeline.selection();
        let mut marker = EventDraft::new(EventKind::Checkpoint);
        marker.payload.insert("snapshot".into(), json!({}));
        let checkpoint = marker.id;
        timeline.append_test_fact("before", marker).unwrap();
        // Keep the first accepted reply and its state change on different pages.
        let prior = (0..254)
            .map(|_| EventDraft::new(EventKind::UnityEvent))
            .collect();
        timeline
            .store
            .append(selection.branch_id, 1, "prefix", json!({}), prior)
            .unwrap();
        let actor = CharacterId::Kind;
        for (expected_revision, attitude) in [(0, 62.0), (1, 64.0)] {
            let turn = timeline
                .capture_turn(actor, None, timeline.anchor())
                .unwrap();
            let state = crate::character_state::CharacterBehavior {
                attitude,
                ..Default::default()
            };
            timeline
                .append_reply(GeneratedReply {
                    request: RequestId::new(),
                    intent: TurnIntent::Initiate,
                    turn,
                    expected_revision,
                    content: json!([{"text":"Hi"}]),
                    audience: ConversationAudience::private_to(actor),
                    effects: vec![AppliedEffect::CharacterStateChanged(state)],
                })
                .unwrap();
        }
        let facts = timeline.read_prefix(timeline.anchor()).unwrap();
        let reply = facts
            .iter()
            .find(|f| f.draft.kind == EventKind::CharacterMessage)
            .unwrap();
        timeline
            .fork_and_select_checkpoint(
                checkpoint,
                BranchId::new(),
                selection,
                timeline.anchor().through,
            )
            .unwrap();
        let last = facts
            .iter()
            .rev()
            .find(|f| f.draft.kind == EventKind::CharacterMessage)
            .unwrap();
        let stats = timeline
            .behaviors_after_replies(&[(actor, last), (actor, reply)])
            .unwrap();
        assert_eq!((stats[0].attitude, stats[1].attitude), (64.0, 62.0));
        assert!(
            timeline
                .behaviors_after_replies(&[(CharacterId::Crazy, reply)])
                .is_err()
        );
    }

    #[test]
    fn legacy_accept_does_not_answer_a_forgotten_trigger() {
        let mut timeline = SessionTimeline::new();
        let request = RequestId::new();
        let trigger = EventId::new();
        timeline
            .publish_player_message(CharacterId::Crazy, trigger, Arc::from("hello"))
            .unwrap();
        let turn = timeline
            .capture_turn(CharacterId::Crazy, Some(trigger), timeline.anchor())
            .unwrap();
        let mut reset = EventDraft::new(EventKind::CharacterContextReset);
        reset.observers.insert(CharacterId::Crazy);
        timeline
            .store
            .append(timeline.branch, 1, "reset", json!({}), vec![reset])
            .unwrap();
        assert!(
            timeline
                .append_reply(GeneratedReply {
                    request,
                    intent: TurnIntent::Reply(trigger),
                    turn,
                    expected_revision: 0,
                    content: json!("answer"),
                    audience: ConversationAudience::private_to(CharacterId::Crazy),
                    effects: Vec::new(),
                })
                .is_err()
        );
        assert_eq!(timeline.anchor().through, 2);
    }

    fn reset_and_retell(
        store: &mut dyn TimelineRepository,
        branch: BranchId,
        original: EventId,
        key: &str,
    ) {
        let mut reset = EventDraft::new(EventKind::CharacterContextReset);
        reset.observers.insert(CharacterId::Crazy);
        let mut retelling = EventDraft::new(EventKind::PlayerMessage);
        retelling.actor = Some("player".into());
        retelling.observers.insert(CharacterId::Crazy);
        retelling.links.push(CausalLink {
            relation: CausalRelation::CausedBy,
            event_id: original,
        });
        let retelling_id = retelling.id;
        let head = store.branch(branch).unwrap().head_sequence;
        store
            .append(branch, head, key, json!({}), vec![reset, retelling])
            .unwrap();
        assert!(
            !store
                .knows(branch, CharacterId::Crazy, original, None)
                .unwrap()
        );
        assert!(
            store
                .knows(branch, CharacterId::Crazy, retelling_id, None)
                .unwrap()
        );
    }

    fn assert_stale_pin(
        timeline: &SessionTimeline,
        pin: TimelineTurn,
        original: EventId,
        at: ContextAnchor,
    ) {
        assert!(
            timeline
                .capture_turn(CharacterId::Crazy, Some(original), at)
                .is_err()
        );
        assert_eq!(pin.context_head, at.through);
        assert_eq!(pin.context_epoch, 0);
        assert!(
            timeline
                .store
                .context_epoch(timeline.branch, CharacterId::Crazy)
                .unwrap()
                > 0
        );
        assert_eq!(
            timeline.assert_turn(pin),
            Err(domain::TimelineError::ConcurrentWrite)
        );
    }

    #[test]
    fn captured_epoch_cannot_be_replaced_by_later_reset_and_retelling() {
        let mut timeline = SessionTimeline::new();
        let original = EventId::new();
        timeline
            .publish_player_message(CharacterId::Crazy, original, Arc::from("original"))
            .unwrap();
        let captured = timeline
            .capture_context(CharacterId::Crazy, ContextPosition::Latest)
            .unwrap();
        let at = captured.read_version.anchor;
        assert_eq!(captured.view.messages()[0].content, "original");

        let pin = timeline
            .capture_turn(CharacterId::Crazy, Some(original), at)
            .unwrap();
        let branch = timeline.branch;
        reset_and_retell(
            timeline.store.as_mut(),
            branch,
            original,
            "reset-and-retell",
        );
        assert_stale_pin(&timeline, pin, original, at);
        assert_eq!(captured.view.messages()[0].content, "original");

        let before = timeline.anchor().through;
        assert_eq!(
            timeline.append_reply(GeneratedReply {
                request: RequestId::new(),
                intent: TurnIntent::React(original),
                turn: pin,
                expected_revision: 0,
                content: json!("reaction"),
                audience: ConversationAudience::private_to(CharacterId::Crazy),
                effects: Vec::new(),
            }),
            Err(domain::TimelineError::ConcurrentWrite)
        );
        assert_eq!(timeline.anchor().through, before);
    }

    #[test]
    fn newer_unrelated_facts_do_not_invalidate_a_captured_epoch() {
        let mut timeline = SessionTimeline::new();
        let original = EventId::new();
        timeline
            .publish_player_message(CharacterId::Crazy, original, Arc::from("original"))
            .unwrap();
        let at = timeline
            .capture_context(CharacterId::Crazy, ContextPosition::Latest)
            .unwrap()
            .read_version
            .anchor;
        timeline
            .publish_player_message(CharacterId::Crazy, EventId::new(), Arc::from("later"))
            .unwrap();
        let pin = timeline
            .capture_turn(CharacterId::Crazy, Some(original), at)
            .unwrap();
        assert_eq!(pin.context_head, at.through);
        assert_eq!(pin.context_epoch, 0);
        timeline.assert_turn(pin).unwrap();
    }

    #[cfg(feature = "sqlite-system")]
    #[test]
    fn external_sqlite_reset_and_retelling_cannot_repin_old_prompt() {
        let path =
            std::env::temp_dir().join(format!("neuromita-snapshot-epoch-{}.db", Uuid::new_v4()));
        let session = SessionId::new();
        let branch = BranchId::new();
        let mut timeline = SessionTimeline::from_config(TimelineConfig::Sqlite {
            database: path.clone(),
            session,
            root: branch,
        })
        .unwrap();
        let original = EventId::new();
        timeline
            .publish_player_message(CharacterId::Crazy, original, Arc::from("original"))
            .unwrap();
        let at = timeline
            .capture_context(CharacterId::Crazy, ContextPosition::Latest)
            .unwrap()
            .read_version
            .anchor;
        let pin = timeline
            .capture_turn(CharacterId::Crazy, Some(original), at)
            .unwrap();
        let mut external = storage::SqliteTimelineRepository::open(&path).unwrap();
        reset_and_retell(&mut external, branch, original, "remote-reset-and-retell");
        assert_stale_pin(&timeline, pin, original, at);

        let before = timeline.anchor().through;
        assert_eq!(
            timeline.append_reply(GeneratedReply {
                request: RequestId::new(),
                intent: TurnIntent::React(original),
                turn: pin,
                expected_revision: 0,
                content: json!("reaction"),
                audience: ConversationAudience::private_to(CharacterId::Crazy),
                effects: Vec::new(),
            }),
            Err(domain::TimelineError::ConcurrentWrite)
        );
        assert_eq!(timeline.anchor().through, before);
        drop(external);
        drop(timeline);
        for suffix in ["", "-shm", "-wal"] {
            let _ = std::fs::remove_file(format!("{}{}", path.display(), suffix));
        }
    }

    #[cfg(feature = "sqlite-system")]
    #[test]
    fn standalone_message_remains_durable_without_request_receipt() {
        let path = std::env::temp_dir().join(format!(
            "neuromita-standalone-message-{}.db",
            uuid::Uuid::new_v4()
        ));
        let session = SessionId::new();
        let root = BranchId::new();
        let id = EventId::new();
        for reopen in [false, true] {
            let mut timeline = SessionTimeline::from_config(TimelineConfig::Sqlite {
                database: path.clone(),
                session,
                root,
            })
            .unwrap();
            if !reopen {
                timeline
                    .publish_player_message(CharacterId::Crazy, id, Arc::from("independent input"))
                    .unwrap();
            }
            let events = timeline.events();
            assert_eq!(events.len(), 1);
            assert_eq!(events[0].id, id);
            assert_eq!(events[0].request_id, None);
            let captured = timeline
                .capture_context(CharacterId::Crazy, ContextPosition::Latest)
                .unwrap();
            assert_eq!(captured.view.messages()[0].content, "independent input");
        }
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    #[cfg(feature = "sqlite-system")]
    #[test]
    fn memory_replays_historical_branch_prefix_and_sqlite_reopen() {
        use domain::{MemoryId, MemoryPriority, MemoryRecord};
        let path = std::env::temp_dir().join(format!("neuromita-memory-{}.db", Uuid::new_v4()));
        let session = SessionId::new();
        let root = BranchId::new();
        let memory_id = MemoryId::new();
        let initial;
        let updated;
        {
            let mut timeline = SessionTimeline::from_config(TimelineConfig::Sqlite {
                database: path.clone(),
                session,
                root,
            })
            .unwrap();
            let original = MemoryRecord {
                entities: Vec::new(),
                id: memory_id,
                priority: MemoryPriority::High,
                content: "first fact".into(),
                kind: crate::memory::MemoryKind::Fact,
                state: crate::memory::MemoryState::Active,
                protected: false,
                lore_date: None,
                origin: None,
                expires_at_unix_ms: None,
            };
            let turn = timeline
                .capture_turn(CharacterId::Crazy, None, timeline.anchor())
                .unwrap();
            timeline
                .append_reply(GeneratedReply {
                    request: RequestId::new(),
                    intent: TurnIntent::Initiate,
                    turn,
                    expected_revision: 0,
                    content: json!([{"text":"One"}]),
                    audience: ConversationAudience::private_to(CharacterId::Crazy),
                    effects: vec![AppliedEffect::CharacterMemoryChanged(MemoryChange::Upsert(
                        original,
                    ))],
                })
                .unwrap();
            initial = timeline.anchor();
            let changed = MemoryRecord {
                entities: Vec::new(),
                id: memory_id,
                priority: MemoryPriority::Critical,
                content: "corrected fact".into(),
                kind: crate::memory::MemoryKind::Fact,
                state: crate::memory::MemoryState::Active,
                protected: false,
                lore_date: None,
                origin: None,
                expires_at_unix_ms: None,
            };
            let turn = timeline
                .capture_turn(CharacterId::Crazy, None, timeline.anchor())
                .unwrap();
            timeline
                .append_reply(GeneratedReply {
                    request: RequestId::new(),
                    intent: TurnIntent::Initiate,
                    turn,
                    expected_revision: 1,
                    content: json!([{"text":"Two"}]),
                    audience: ConversationAudience::private_to(CharacterId::Crazy),
                    effects: vec![AppliedEffect::CharacterMemoryChanged(MemoryChange::Upsert(
                        changed,
                    ))],
                })
                .unwrap();
            updated = timeline.anchor();
            timeline
                .reset_character_context(timeline.selection(), CharacterId::Crazy, EventId::new())
                .unwrap();
        }
        {
            let timeline = SessionTimeline::from_config(TimelineConfig::Sqlite {
                database: path.clone(),
                session,
                root,
            })
            .unwrap();
            let first = timeline
                .character_memories_at(CharacterId::Crazy, initial)
                .unwrap()
                .list();
            assert_eq!(first.len(), 1);
            assert_eq!(first[0].content, "first fact");
            let later = timeline
                .character_memories_at(CharacterId::Crazy, updated)
                .unwrap()
                .list();
            assert_eq!(later[0].id, memory_id);
            assert_eq!(later[0].content, "corrected fact");
            assert_eq!(
                timeline
                    .character_memories_at(CharacterId::Crazy, timeline.anchor())
                    .unwrap()
                    .list(),
                later
            );
            assert!(
                timeline
                    .character_memories_at(CharacterId::Kind, timeline.anchor())
                    .unwrap()
                    .list()
                    .is_empty()
            );
        }
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    #[cfg(feature = "sqlite-system")]
    #[test]
    fn working_state_replays_from_sqlite_and_resets_at_historical_anchor() {
        let path =
            std::env::temp_dir().join(format!("neuromita-working-effect-{}.db", Uuid::new_v4()));
        let session = SessionId::new();
        let root = BranchId::new();
        let original_anchor;
        let reset_anchor;
        let snapshot = CharacterWorkingState {
            focus: "Need to clarify the question".into(),
            open_loops: vec!["Confirm intent".into()],
            ..CharacterWorkingState::default()
        };
        {
            let mut timeline = SessionTimeline::from_config(TimelineConfig::Sqlite {
                database: path.clone(),
                session,
                root,
            })
            .unwrap();
            let turn = timeline
                .capture_turn(CharacterId::Crazy, None, timeline.anchor())
                .unwrap();
            timeline
                .append_reply(GeneratedReply {
                    request: RequestId::new(),
                    intent: TurnIntent::Initiate,
                    turn,
                    expected_revision: 0,
                    content: json!([{"text":"Hello"}]),
                    audience: ConversationAudience::private_to(CharacterId::Crazy),
                    effects: vec![AppliedEffect::CharacterWorkingStateReplaced(
                        snapshot.clone(),
                    )],
                })
                .unwrap();
            assert_eq!(timeline.anchor().through, 2);
            original_anchor = timeline.anchor();
            timeline
                .reset_character_context(timeline.selection(), CharacterId::Crazy, EventId::new())
                .unwrap();
            reset_anchor = timeline.anchor();
        }
        {
            let timeline = SessionTimeline::from_config(TimelineConfig::Sqlite {
                database: path.clone(),
                session,
                root,
            })
            .unwrap();
            assert_eq!(
                timeline
                    .character_working_state_at(CharacterId::Crazy, original_anchor)
                    .unwrap(),
                snapshot
            );
            assert!(
                timeline
                    .character_working_state_at(CharacterId::Crazy, reset_anchor)
                    .unwrap()
                    .is_empty()
            );
            assert!(
                timeline
                    .character_working_state_at(CharacterId::Kind, original_anchor)
                    .unwrap()
                    .is_empty()
            );
            assert_eq!(
                timeline
                    .character_behavior_at(CharacterId::Crazy, reset_anchor)
                    .unwrap(),
                CharacterBehavior::default()
            );
        }
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    #[test]
    fn legacy_api_is_backed_by_the_only_canonical_event_store() {
        let mut timeline = SessionTimeline::new();
        let event = EventId::new();
        timeline
            .publish_player_message(CharacterId::Crazy, event, Arc::from("hello"))
            .unwrap();
        assert_eq!(timeline.store.world(timeline.branch).unwrap().len(), 1);
        assert_eq!(timeline.events().len(), 1);
        assert_eq!(
            timeline
                .capture_context(CharacterId::Crazy, ContextPosition::Latest)
                .unwrap()
                .view
                .count(),
            1
        );
        assert_eq!(
            timeline
                .capture_context(CharacterId::Kind, ContextPosition::Latest)
                .unwrap()
                .view
                .count(),
            0
        );
    }

    #[test]
    fn actor_binding_rejects_rebinding_an_actor_to_another_template() {
        let mut timeline = SessionTimeline::new();
        let owner = domain::CharacterOwner::instance(
            domain::ActorKey::new(timeline.session(), domain::ActorId::new()),
            CharacterId::Crazy,
        );
        timeline.store.bind_owner(owner).unwrap();
        let conflicting = domain::CharacterOwner::instance(
            domain::ActorKey::new(owner.session(), owner.actor()),
            CharacterId::Kind,
        );
        assert_eq!(
            timeline.store.bind_owner(conflicting),
            Err(domain::TimelineError::Conflict)
        );
        assert_eq!(timeline.owners().unwrap().last().copied(), Some(owner));
    }

    #[test]
    fn a_session_owns_exactly_one_primary_actor_per_template() {
        let mut timeline = SessionTimeline::new();
        let session = timeline.session();
        let primary = timeline
            .store
            .ensure_primary_owner(session, CharacterId::Crazy)
            .unwrap();
        assert!(primary.is_primary());
        assert_eq!(
            timeline
                .store
                .ensure_primary_owner(session, CharacterId::Crazy)
                .unwrap(),
            primary
        );
        let second_primary = domain::CharacterOwner::primary(
            domain::ActorKey::new(session, domain::ActorId::new()),
            CharacterId::Crazy,
        );
        assert_eq!(
            timeline.store.bind_owner(second_primary),
            Err(domain::TimelineError::Conflict)
        );
        let owners = timeline.owners().unwrap();
        for template in CharacterId::ALL {
            let primaries = owners
                .iter()
                .filter(|owner| owner.is_primary() && owner.template() == template)
                .count();
            assert_eq!(primaries, 1, "template {template:?}");
        }
    }

    #[test]
    fn one_actor_identity_cannot_belong_to_two_sessions() {
        let mut timeline = SessionTimeline::new();
        let first = timeline.owners().unwrap()[0];
        let other_session = domain::SessionId::new();
        let stolen = domain::CharacterOwner::instance(
            domain::ActorKey::new(other_session, first.actor()),
            first.template(),
        );
        assert_eq!(
            timeline.store.bind_owner(stolen),
            Err(domain::TimelineError::Conflict)
        );
        assert_eq!(
            timeline
                .owners()
                .unwrap()
                .iter()
                .filter(|owner| owner.actor() == first.actor())
                .count(),
            1
        );
    }
}
