use std::{
    collections::BTreeSet,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use thiserror::Error;
use uuid::Uuid;

pub use crate::character::state::{CharacterBehavior, CharacterStateDelta, CharacterWorkingState};
use crate::identity::{ActorId, CharacterId, EventId};
use crate::memory::MemoryChange;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SessionId(pub Uuid);

impl SessionId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for SessionId {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BranchId(pub Uuid);

impl BranchId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for BranchId {
    fn default() -> Self {
        Self::new()
    }
}

/// Mutable-state key of one character instance inside a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ActorKey {
    pub session: SessionId,
    pub actor: ActorId,
}

impl ActorKey {
    pub fn new(session: SessionId, actor: ActorId) -> Self {
        Self { session, actor }
    }
}

/// Namespaces legacy template projections and exact actor projections without
/// inferring one from the other, even for the primary actor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ContextOwner {
    Template(CharacterId),
    Actor(ActorKey),
}

/// Why one instance exists in a session.
///
/// The primary instance is the one that template-addressed APIs, settings and
/// the single-character interface resolve to. A session has at most one primary
/// instance per template, while ordinary instances of the same template may
/// coexist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActorRole {
    Primary,
    Instance,
}

/// Canonical binding of an instance key to its character template.
///
/// The timeline resolves the binding before an owner exists, so the fields stay
/// private and callers read them through accessors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharacterOwner {
    key: ActorKey,
    template: CharacterId,
    role: ActorRole,
}

impl CharacterOwner {
    pub(crate) fn primary(key: ActorKey, template: CharacterId) -> Self {
        Self {
            key,
            template,
            role: ActorRole::Primary,
        }
    }

    pub(crate) fn instance(key: ActorKey, template: CharacterId) -> Self {
        Self {
            key,
            template,
            role: ActorRole::Instance,
        }
    }

    pub fn key(&self) -> ActorKey {
        self.key
    }

    pub fn session(&self) -> SessionId {
        self.key.session
    }

    pub fn actor(&self) -> ActorId {
        self.key.actor
    }

    pub fn template(&self) -> CharacterId {
        self.template
    }

    pub fn role(&self) -> ActorRole {
        self.role
    }

    pub fn is_primary(&self) -> bool {
        self.role == ActorRole::Primary
    }
}

/// Who authored or is addressed by a timeline event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum EventActor {
    Player,
    Character(ActorId),
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum EventKind {
    PlayerMessage,
    CharacterMessage,
    CharacterObservation,
    CharacterStateChanged,
    CharacterWorkingStateReplaced,
    CharacterVariablesChanged,
    CharacterMemoryChanged,
    ReminderScheduled,
    ReminderUpdated,
    ReminderDeleted,
    ReminderFired,
    ReminderDeliveryFailed,
    ReminderDeliverySettled,
    ReminderDeliveryRetried,
    ReminderToolResult,
    CharacterJoined,
    CharacterLeft,
    UnityEvent,
    GameStarted,
    GameAction,
    GameEnded,
    GameStateCaptured,
    PlayerInactive,
    ProactiveOpportunity,
    SessionNote,
    MessageHidden,
    MessageRevised,
    MessageRestored,
    CharacterContextReset,
    CharacterKnowledgeForgotten,
    CharacterKnowledgeRevealed,
    Checkpoint,
    BranchCreated,
    RegenerateAdmitted,
    RegenerateAbandoned,
    RegenerateMayHaveDispatched,
}

impl EventKind {
    pub(crate) fn is_message(self) -> bool {
        matches!(self, Self::PlayerMessage | Self::CharacterMessage)
    }
}

/// Materialized, committed effect owned by the canonical Timeline domain.
/// Other modules produce this value but Timeline never depends on the generator.
#[derive(Debug, Clone, PartialEq)]
pub enum AppliedEffect {
    CharacterStateChanged(CharacterBehavior),
    CharacterWorkingStateReplaced(CharacterWorkingState),
    CharacterVariablesChanged(std::collections::BTreeMap<String, Value>),
    CharacterMemoryChanged(MemoryChange),
    /// Sanitized public match fact committed together with the reply.
    GameAdvanced(crate::games::GameFact),
    ReminderChanged(crate::reminders::ReminderChange),
    ReminderToolResult(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CausalRelation {
    ReplyTo,
    ReactTo,
    CausedBy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CausalLink {
    pub relation: CausalRelation,
    pub event_id: EventId,
}

/// Exact conversation routing. Only `seen_by` grants direct observation.
/// IDs are resolved in the event's owning session, never through a template.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActorEventAudience {
    pub speaker: EventActor,
    pub targets: BTreeSet<EventActor>,
    pub participants: BTreeSet<EventActor>,
    pub seen_by: BTreeSet<ActorId>,
}

/// Domain interface for an immutable occurrence, independent of its storage representation.
/// The Timeline decides effective knowledge using actual witnesses and reset history.
pub trait Event {
    fn event_id(&self) -> EventId;
    fn kind(&self) -> EventKind;
    fn witnesses(&self) -> BTreeSet<CharacterId>;
    fn links(&self) -> &[CausalLink];
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventDraft {
    pub id: EventId,
    pub kind: EventKind,
    pub payload: Map<String, Value>,
    pub actor: Option<String>,
    pub observers: BTreeSet<CharacterId>,
    /// Present only on exact events; template facts keep their existing JSON shape.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor_audience: Option<ActorEventAudience>,
    pub links: Vec<CausalLink>,
    pub external_message_id: Option<String>,
    pub occurred_at_unix_ms: u64,
    pub schema_version: u32,
}

impl EventDraft {
    pub fn new(kind: EventKind) -> Self {
        Self {
            id: EventId::new(),
            kind,
            payload: Map::new(),
            actor: None,
            observers: BTreeSet::new(),
            actor_audience: None,
            links: Vec::new(),
            external_message_id: None,
            occurred_at_unix_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_millis() as u64)
                .unwrap_or(0),
            schema_version: 1,
        }
    }

    pub fn actor_context_reset(actor: ActorId) -> Self {
        let mut draft = Self::new(EventKind::CharacterContextReset);
        draft.actor_audience = Some(ActorEventAudience {
            speaker: EventActor::System,
            targets: [EventActor::Character(actor)].into(),
            participants: BTreeSet::new(),
            seen_by: [actor].into(),
        });
        draft
    }

    pub(crate) fn validate_exact_audience(
        &self,
        owns: &mut impl FnMut(ActorId) -> Result<bool, TimelineError>,
    ) -> Result<(), TimelineError> {
        let Some(audience) = &self.actor_audience else {
            return Ok(());
        };
        if self.actor.is_some() || !self.observers.is_empty() || !self.links.is_empty() {
            return Err(TimelineError::Invalid("invalid exact conversation event"));
        }

        if self.kind == EventKind::CharacterContextReset {
            let actor = audience
                .seen_by
                .first()
                .filter(|_| audience.seen_by.len() == 1)
                .copied()
                .ok_or(TimelineError::Invalid(
                    "exact context reset must have one actor",
                ))?;
            if audience.speaker != EventActor::System
                || audience.targets != [EventActor::Character(actor)].into()
                || !audience.participants.is_empty()
                || !self.payload.is_empty()
                || self.external_message_id.is_some()
            {
                return Err(TimelineError::Invalid("invalid exact context reset"));
            }
            return if owns(actor)? {
                Ok(())
            } else {
                Err(TimelineError::Invalid(
                    "context actor is not in this session",
                ))
            };
        }

        let speaker_matches_kind = match audience.speaker {
            EventActor::Player => self.kind == EventKind::PlayerMessage,
            EventActor::Character(actor) => {
                self.kind == EventKind::CharacterMessage && audience.seen_by.contains(&actor)
            }
            EventActor::System => false,
        };
        let id = self
            .external_message_id
            .as_deref()
            .filter(|id| !id.is_empty() && id.trim() == *id && id.len() <= 256);
        let content = self
            .payload
            .get("content")
            .filter(|value| value.as_str().is_some_and(|text| !text.trim().is_empty()));
        let message = self.payload.get("message").and_then(Value::as_object);
        if !speaker_matches_kind
            || audience.seen_by.is_empty()
            || id.is_none()
            || self.payload.get("message_id").and_then(Value::as_str) != id
            || content.is_none()
            || self.payload.len() != 3
            || !message.is_some_and(|fields| fields.len() == 1 && fields.get("content") == content)
        {
            return Err(TimelineError::Invalid("invalid exact conversation event"));
        }

        let mut actors = audience.seen_by.clone();
        for role in std::iter::once(&audience.speaker)
            .chain(&audience.targets)
            .chain(&audience.participants)
        {
            match role {
                EventActor::Player => {}
                EventActor::Character(id) => {
                    actors.insert(*id);
                }
                EventActor::System => {
                    return Err(TimelineError::Invalid(
                        "system cannot be a conversation participant",
                    ));
                }
            }
        }
        for actor in actors {
            if !owns(actor)? {
                return Err(TimelineError::Invalid(
                    "conversation actor is not in this session",
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn same_intent(&self, other: &Self) -> bool {
        let mut left = self.clone();
        let mut right = other.clone();
        left.occurred_at_unix_ms = 0;
        right.occurred_at_unix_ms = 0;
        left.links
            .sort_by_key(|link| (link.relation as u8, link.event_id.0));
        right
            .links
            .sort_by_key(|link| (link.relation as u8, link.event_id.0));
        left == right
    }
}

impl Event for EventDraft {
    fn event_id(&self) -> EventId {
        self.id
    }
    fn kind(&self) -> EventKind {
        self.kind
    }
    fn witnesses(&self) -> BTreeSet<CharacterId> {
        self.observers.clone()
    }
    fn links(&self) -> &[CausalLink] {
        &self.links
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimelineFact {
    pub session_id: SessionId,
    pub branch_id: BranchId,
    pub sequence: u64,
    pub draft: EventDraft,
}

impl TimelineFact {
    pub(crate) fn witnessed_by_actor(&self, actor: ActorKey) -> bool {
        self.session_id == actor.session
            && self
                .draft
                .actor_audience
                .as_ref()
                .is_some_and(|audience| audience.seen_by.contains(&actor.actor))
    }
}

impl Event for TimelineFact {
    fn event_id(&self) -> EventId {
        self.draft.event_id()
    }
    fn kind(&self) -> EventKind {
        self.draft.kind()
    }
    fn witnesses(&self) -> BTreeSet<CharacterId> {
        self.draft.witnesses()
    }
    fn links(&self) -> &[CausalLink] {
        self.draft.links()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownEvent {
    pub fact: TimelineFact,
    pub learned_at: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BranchInfo {
    pub id: BranchId,
    pub session_id: SessionId,
    pub parent: Option<BranchId>,
    pub fork_sequence: u64,
    pub head_sequence: u64,
    pub checkpoint: Option<EventId>,
}

/// Context scopes never fall back to one another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppendContextGuard {
    Template(CharacterId, u64, Option<EventId>),
    Actor(ActorContextFence),
}

/// Immutable exact projection pinned for a pending text turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActorContextFence {
    pub(crate) branch: BranchId,
    pub(crate) owner: ActorKey,
    pub(crate) through: u64,
    pub(crate) epoch: u64,
    pub(crate) trigger: Option<EventId>,
}

impl ActorContextFence {
    pub(crate) fn verify(
        self,
        branch: BranchInfo,
        current_epoch: u64,
        trigger: Option<&TimelineFact>,
    ) -> Result<(), TimelineError> {
        if self.branch != branch.id
            || self.owner.session != branch.session_id
            || self.through > branch.head_sequence
            || self.epoch != current_epoch
            || self.epoch > self.through
        {
            return Err(TimelineError::ConcurrentWrite);
        }
        if let Some(expected) = self.trigger
            && !trigger.is_some_and(|fact| {
                fact.draft.id == expected
                    && fact.draft.kind.is_message()
                    && fact.sequence > self.epoch
                    && fact.sequence <= self.through
                    && fact.witnessed_by_actor(self.owner)
            })
        {
            return Err(TimelineError::ConcurrentWrite);
        }
        Ok(())
    }
}

/// Preconditions for accepting an event into the currently selected timeline.
/// A durable repository checks these in the same transaction as the append.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppendGuard {
    pub selection_generation: u64,
    pub context: Option<AppendContextGuard>,
    /// Expected revision of canonical accepted replies, checked with the append.
    pub accepted_reply_revision: Option<(CharacterId, u64)>,
}

impl AppendGuard {
    pub const fn template_context(
        character: CharacterId,
        epoch: u64,
        trigger: Option<EventId>,
    ) -> AppendContextGuard {
        AppendContextGuard::Template(character, epoch, trigger)
    }

    /// Keep a typed turn from authoring a different actor's fact or creating a
    /// legacy effect. A trusted context-free publication is a distinct path.
    pub(crate) fn validate_scope(self, drafts: &[EventDraft]) -> Result<(), TimelineError> {
        match self.context {
            Some(AppendContextGuard::Actor(fence)) => {
                if self.accepted_reply_revision.is_some()
                    || !matches!(drafts, [draft] if draft.kind == EventKind::CharacterMessage
                    && draft.actor_audience.as_ref().is_some_and(|audience| {
                        audience.speaker == EventActor::Character(fence.owner.actor)
                    }))
                {
                    return Err(TimelineError::Invalid(
                        "append does not belong to exact turn owner",
                    ));
                }
            }
            Some(AppendContextGuard::Template(..)) | None => {
                if (self.context.is_some() || self.accepted_reply_revision.is_some())
                    && drafts.iter().any(|draft| draft.actor_audience.is_some())
                {
                    return Err(TimelineError::Invalid(
                        "template guard cannot authorize exact event",
                    ));
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Error, PartialEq, Eq)]
pub enum TimelineError {
    #[error("timeline branch or event was not found in this branch world")]
    NotFound,
    #[error("timeline identity is already used for different semantic content")]
    Conflict,
    #[error("timeline branch head advanced since the command was prepared")]
    ConcurrentWrite,
    #[error("invalid timeline operation: {0}")]
    Invalid(&'static str),
    #[error("timeline storage failed: {0}")]
    Storage(String),
    #[error(
        "snapshot link was created at {destination:?}, but directory sync failed: {cause}; publication durability is unknown"
    )]
    SnapshotPublicationUncertain { destination: PathBuf, cause: String },
}

#[cfg(test)]
mod character_behavior_tests {
    use super::*;

    #[test]
    fn proposed_deltas_use_bounded_python_default_scale() {
        let initial = CharacterBehavior::default();
        assert_eq!(initial.attitude, 60.0);
        assert_eq!(initial.boredom, 10.0);
        assert_eq!(initial.stress, 5.0);
        let delta = CharacterStateDelta {
            attitude: 1000.0,
            boredom: -1000.0,
            stress: -1.0,
        };
        let next = initial.apply(delta).unwrap();
        assert_eq!(next.attitude, 66.0);
        assert_eq!(next.boredom, 4.0);
        assert_eq!(next.stress, 4.0);
        let capped = CharacterBehavior {
            attitude: 100.0,
            boredom: 0.0,
            stress: 100.0,
        };
        assert_eq!(capped.apply(delta).unwrap().attitude, 100.0);
        assert_eq!(capped.apply(delta).unwrap().boredom, 0.0);
        assert!(
            initial
                .apply(CharacterStateDelta {
                    attitude: f64::NAN,
                    boredom: 0.0,
                    stress: 0.0,
                })
                .is_none()
        );
    }
}
