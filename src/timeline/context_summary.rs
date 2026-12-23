use super::{
    ContextAnchor, SessionTimeline, TimelineSelection,
    domain::{CharacterMemories, CharacterWorkingState, TimelineError, TimelineFact},
};
use crate::{
    character_state::CharacterState,
    games::GameSlot,
    identity::{CharacterId, EventId},
};

const CONTEXT_RULES_VERSION: u32 = 1;

/// Identity of an inspected context. Each summary is specific to the observer
/// and cutoff, even when multiple branches share the same physical events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextReadVersion {
    pub anchor: ContextAnchor,
    pub character: CharacterId,
    pub branch_head: u64,
    pub knowledge_epoch: u64,
    pub selection: TimelineSelection,
    pub storage_revision: Option<u64>,
    pub rules: u32,
}

impl ContextReadVersion {
    pub(super) fn new(
        anchor: ContextAnchor,
        character: CharacterId,
        branch_head: u64,
        knowledge_epoch: u64,
        selection: TimelineSelection,
        storage_revision: Option<u64>,
    ) -> Self {
        Self {
            anchor,
            character,
            branch_head,
            knowledge_epoch,
            selection,
            storage_revision,
            rules: CONTEXT_RULES_VERSION,
        }
    }
}

#[derive(Clone)]
pub(super) struct ContextSummary {
    pub state: CharacterState,
    pub accepted_state_changes:
        std::sync::Arc<crate::timeline::character_projection::AcceptedStateChanges>,
    pub working_state: CharacterWorkingState,
    pub variables: std::collections::BTreeMap<String, serde_json::Value>,
    pub memories: CharacterMemories,
    pub game: GameSlot,
    pub game_token: Option<EventId>,
}

impl ContextSummary {
    pub(super) fn from_facts(
        character: CharacterId,
        at: ContextAnchor,
        facts: &[TimelineFact],
    ) -> Result<Self, TimelineError> {
        let replies = super::domain::accepted_reply_count(facts, character)?;
        Self::from_effects(character, at, facts, replies)
    }

    pub(super) fn from_effects(
        character: CharacterId,
        at: ContextAnchor,
        facts: &[TimelineFact],
        replies: u64,
    ) -> Result<Self, TimelineError> {
        use crate::timeline::character_projection as projection;
        let (game, game_token) = SessionTimeline::game_from_facts(character, at, facts)
            .map_err(TimelineError::Storage)?;
        let (state, accepted_state_changes) =
            projection::character_state_projection(facts, character, replies)?;
        Ok(Self {
            state,
            accepted_state_changes: std::sync::Arc::new(accepted_state_changes),
            working_state: projection::character_working_state_at(facts, character)?,
            variables: projection::character_variables_at(facts, character)?,
            memories: projection::character_memories_at(facts, character)?,
            game,
            game_token,
        })
    }
}

pub(super) type IndexedContext = (
    ContextReadVersion,
    ContextSummary,
    Vec<super::domain::KnownEvent>,
);

/// Discardable in-process state summaries. The observer's knowledge and
/// messages are always read from the canonical repository.
#[derive(Default)]
pub(super) struct ContextSummaryCache {
    by_character: std::collections::HashMap<CharacterId, (ContextReadVersion, ContextSummary)>,
    #[cfg(feature = "sqlite-system")]
    conversation: std::collections::HashMap<CharacterId, ConversationProjection>,
}

#[cfg(feature = "sqlite-system")]
struct ConversationProjection {
    prefix: super::prefix::CommittedPrefix,
    knowledge_epoch: u64,
    state: CharacterState,
    fold: super::domain::MessageIdentityProjection,
}

impl ContextSummaryCache {
    pub(super) fn get_or_project(
        &mut self,
        version: ContextReadVersion,
        project: impl FnOnce() -> Result<ContextSummary, TimelineError>,
    ) -> Result<ContextSummary, TimelineError> {
        if let Some((cached_version, summary)) = self.by_character.get(&version.character)
            && *cached_version == version
        {
            return Ok(summary.clone());
        }
        let summary = project()?;
        self.by_character
            .insert(version.character, (version, summary.clone()));
        Ok(summary)
    }
}

#[cfg(feature = "sqlite-system")]
impl ContextSummaryCache {
    /// One current read model per observer, not a second canonical state owner.
    /// A knowledge epoch change invalidates the subjective identity fold, but
    /// cannot revoke already committed character state or reply counts.
    pub(super) fn conversation_view(
        &mut self,
        version: ContextReadVersion,
        prefix: super::prefix::CommittedPrefix,
        mut certifies: impl FnMut(super::prefix::CommittedPrefix) -> Result<bool, TimelineError>,
        read_known: impl FnOnce(u64) -> Result<Vec<super::domain::KnownEvent>, TimelineError>,
        read_state: impl FnOnce(u64) -> Result<(Vec<TimelineFact>, u64), TimelineError>,
    ) -> Result<crate::timeline::CharacterConversationView, TimelineError> {
        let character = version.character;
        let prior = match self.conversation.get(&character) {
            Some(prior) if certifies(prior.prefix)? => Some(prior),
            _ => None,
        };
        let state_after = prior.map_or(0, |entry| entry.prefix.anchor.through);
        let identity_after = prior
            .filter(|entry| entry.knowledge_epoch == version.knowledge_epoch)
            .map(|entry| entry.prefix.anchor.through);
        // Complete all fallible reads and state validation before changing a
        // cached fold. Both reads share the same repository snapshot.
        let known = read_known(identity_after.unwrap_or(0))?;
        let (facts, replies) = read_state(state_after)?;
        let state = crate::timeline::character_projection::advance_character_state(
            prior.map(|entry| &entry.state),
            &facts,
            character,
            replies,
        )?;
        let entry = self
            .conversation
            .entry(character)
            .or_insert_with(|| ConversationProjection {
                prefix,
                knowledge_epoch: version.knowledge_epoch,
                state: state.clone(),
                fold: Default::default(),
            });
        if identity_after.is_none() {
            entry.fold = Default::default();
        }
        for item in &known {
            entry.fold.observe(character, item);
        }
        entry.prefix = prefix;
        entry.knowledge_epoch = version.knowledge_epoch;
        entry.state = state.clone();
        Ok(crate::timeline::CharacterConversationView {
            state,
            visible_messages: entry.fold.visible().clone(),
        })
    }
}

pub(crate) struct CharacterConversationView {
    pub(crate) state: CharacterState,
    pub(crate) visible_messages: crate::timeline::EventSet,
}
