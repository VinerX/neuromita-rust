use serde_json::{Map, Value};

use crate::identity::CharacterId;

use super::domain::{
    BranchId, CharacterMessageProjection, CharacterWorldProjection, KnownEvent, MessageRole,
    ProjectedMessage, ProjectedWorldEvent, TimelineError, TimelineRepository,
};

fn provider_document(message: ProjectedMessage) -> Map<String, Value> {
    let mut document = message.fields;
    document.insert("message_id".into(), Value::String(message.message_id));
    document.insert(
        "role".into(),
        Value::String(
            match message.role {
                MessageRole::User => "user",
                MessageRole::Assistant => "assistant",
                MessageRole::System => "system",
            }
            .into(),
        ),
    );
    document.insert(
        "speaker".into(),
        message
            .speaker
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    document.insert(
        "sender".into(),
        message.speaker.map(Value::String).unwrap_or(Value::Null),
    );
    document
        .entry("content")
        .or_insert(Value::String(String::new()));
    document.insert(
        "timeline_event_id".into(),
        Value::String(message.event_id.0.to_string()),
    );
    document.insert("timeline_sequence".into(), Value::from(message.sequence));
    document.insert(
        "timeline_learned_at".into(),
        Value::from(message.learned_at),
    );
    document.insert("_history_row_id".into(), Value::from(message.learned_at));
    document
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextEntry {
    Message(ProjectedMessage),
    World(ProjectedWorldEvent),
}

impl ContextEntry {
    fn order(&self) -> (u64, u64) {
        match self {
            Self::Message(message) => (message.learned_at, message.sequence),
            Self::World(event) => (event.learned_at, event.sequence),
        }
    }
}

/// Detached view of a fixed branch prefix; no provider state or mutable character
/// state is stored in the canonical timeline.
#[derive(Debug, Clone)]
pub struct MitaView {
    pub branch: BranchId,
    pub through: u64,
    character: CharacterId,
    projection: CharacterMessageProjection,
    world: CharacterWorldProjection,
}

impl MitaView {
    pub(crate) fn from_facts(
        branch: BranchId,
        through: u64,
        character: CharacterId,
        facts: &[super::domain::TimelineFact],
    ) -> Self {
        let prefix = &facts[..facts.partition_point(|fact| fact.sequence <= through)];
        Self::from_known(
            branch,
            through,
            character,
            &super::domain::character_view(prefix, character),
        )
    }

    pub(crate) fn from_known(
        branch: BranchId,
        through: u64,
        character: CharacterId,
        known: &[KnownEvent],
    ) -> Self {
        Self::project(branch, through, character, known)
    }

    pub(super) fn project<'a>(
        branch: BranchId,
        through: u64,
        character: CharacterId,
        known: impl IntoIterator<Item = &'a KnownEvent>,
    ) -> Self {
        let mut projection = CharacterMessageProjection::new(character);
        let mut world = CharacterWorldProjection::new();
        for event in known {
            projection.observe(event);
            world.observe(event);
        }
        Self {
            branch,
            through,
            character,
            projection,
            world,
        }
    }

    pub fn character(&self) -> CharacterId {
        self.character
    }

    pub fn observer(&self) -> CharacterId {
        self.projection.observer()
    }

    pub fn count(&self) -> usize {
        self.projection.count()
    }

    pub fn context_entry_count(&self) -> usize {
        self.projection.count() + self.world.count()
    }

    /// Lookup uses the same visibility and revision fold as provider messages.
    pub fn message_by_event(&self, id: crate::identity::EventId) -> Option<&ProjectedMessage> {
        self.projection.message_by_event(id)
    }

    pub fn contains(&self, message_id: &str) -> bool {
        self.projection.contains(message_id)
    }

    /// Only changes this detached generation view, never the archive or its assets.
    pub(crate) fn restrict_images(&mut self, allowed: impl Fn(&ProjectedMessage) -> bool) {
        self.projection.restrict_images(allowed);
    }

    pub fn messages(&self) -> Vec<ProjectedMessage> {
        self.projection.messages()
    }

    /// A typed, bounded page of observer-visible canonical messages.
    pub fn message_page(&self, limit: usize, offset: usize) -> Vec<ProjectedMessage> {
        self.projection.page(limit, offset)
    }

    pub fn world_events(&self) -> Vec<ProjectedWorldEvent> {
        self.world.events()
    }

    /// Knowledge in acquisition order, regardless of when the event occurred.
    pub fn context_entries(&self) -> Vec<ContextEntry> {
        let mut entries: Vec<_> = self
            .messages()
            .into_iter()
            .map(ContextEntry::Message)
            .chain(self.world.events().into_iter().map(ContextEntry::World))
            .collect();
        entries.sort_by_key(ContextEntry::order);
        entries
    }

    pub fn provider_messages(&self) -> Vec<Map<String, Value>> {
        self.messages().into_iter().map(provider_document).collect()
    }

    /// The most recent `limit` visible messages, skipping `offset` from the tail.
    pub fn page(&self, limit: usize, offset: usize) -> Vec<Map<String, Value>> {
        self.projection
            .page(limit, offset)
            .into_iter()
            .map(provider_document)
            .collect()
    }
}

pub struct TimelineMessageQueries;

impl TimelineMessageQueries {
    /// Projects observer knowledge at a fixed repository position.
    pub fn capture(
        repository: &dyn TimelineRepository,
        branch: BranchId,
        character: CharacterId,
        through: Option<u64>,
    ) -> Result<MitaView, TimelineError> {
        let info = repository.branch(branch)?;
        let head = through.unwrap_or(info.head_sequence);
        if head > info.head_sequence {
            return Err(TimelineError::Invalid(
                "context position exceeds branch head",
            ));
        }
        let known = repository.view(branch, character, Some(head))?;
        Ok(MitaView::from_known(branch, head, character, &known))
    }
}
