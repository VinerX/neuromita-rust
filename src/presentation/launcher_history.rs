//! User-facing chronology from one committed Timeline prefix. The launcher
//! is not a character's subjective knowledge and cannot authorize generation.
use super::ChatRoster;
use crate::{
    character::{AcceptedReplyDetails, LauncherReplyEffects},
    identity::{CharacterId, EventId},
    timeline::{
        ContextAnchor, EventSet, MessageHistory, SessionTimeline, SharedEventMap,
        conversation::ConversationSpeaker,
        domain::{EventKind, LauncherMessageProjection, MessageRole, TimelineError, TimelineFact},
        prefix::CommittedPrefix,
    },
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
};

/// Shared immutable participant sets, including inherited reply markers.
pub type ParticipantHistory = SharedEventMap<BTreeSet<ConversationSpeaker>>;
pub type AcceptedReplyHistory = SharedEventMap<AcceptedReplyDetails>;

#[derive(Default)]
struct RosterFold {
    events: EventSet,
    inputs: BTreeMap<u64, EventId>,
}

#[derive(Default)]
pub(super) struct RosterHistory {
    pub(super) events: EventSet,
    pub(super) last_input: Option<EventId>,
}

pub(super) struct LauncherHistory {
    pub(super) messages: Arc<MessageHistory>,
    pub(super) accepted_replies: Arc<AcceptedReplyHistory>,
    pub(super) participants: Arc<ParticipantHistory>,
    rosters: HashMap<ChatRoster, RosterHistory>,
}

impl LauncherHistory {
    pub(super) fn roster(&self, roster: ChatRoster) -> Option<&RosterHistory> {
        self.rosters.get(&roster)
    }
}

#[derive(Default)]
struct LauncherFold {
    messages: LauncherMessageProjection,
    participants: Arc<ParticipantHistory>,
    effects: LauncherReplyEffects,
    published_effects: Arc<AcceptedReplyHistory>,
    rosters: HashMap<ChatRoster, RosterFold>,
}

impl LauncherFold {
    fn observe(&mut self, fact: TimelineFact) -> Result<(), TimelineError> {
        let Self {
            messages,
            participants,
            effects,
            published_effects,
            rosters,
        } = self;
        messages.observe(&fact, |event, message, added| {
            // These are notifications from the canonical visibility/revision fold,
            // not an independent interpreter of message action payloads.
            if let Some(roster) = ChatRoster::from_message(message) {
                if added {
                    let entry = rosters.entry(roster).or_default();
                    entry.events.insert(event);
                    if message.role == MessageRole::User {
                        entry.inputs.insert(message.sequence, event);
                    }
                } else if let Some(entry) = rosters.get_mut(&roster) {
                    entry.events.remove(&event);
                    entry.inputs.remove(&message.sequence);
                    if entry.events.is_empty() {
                        rosters.remove(&roster);
                    }
                }
            }
            if added {
                if let Some(details) = effects.details(&event) {
                    Arc::make_mut(published_effects).insert_shared(event, Arc::clone(details));
                }
            } else if published_effects.contains_key(&event) {
                Arc::make_mut(published_effects).remove(&event);
            }
        });
        if let Some(set) = participants_of(&fact, participants) {
            Arc::make_mut(participants).insert_shared(fact.draft.id, set);
        }
        if let Some(reply) = effects.observe(&fact)?
            && messages.is_visible(&reply)
        {
            Arc::make_mut(published_effects).insert_shared(
                reply,
                Arc::clone(effects.details(&reply).expect("new contribution")),
            );
        }
        Ok(())
    }

    fn publish(&self) -> LauncherHistory {
        LauncherHistory {
            messages: Arc::new(self.messages.messages()),
            accepted_replies: Arc::clone(&self.published_effects),
            participants: Arc::clone(&self.participants),
            // At most 2^CharacterId::ALL.len()-1 distinct canonical rosters.
            // Each immutable event set shares its root; only active roster
            // input chronology is kept in the mutable fold.
            rosters: self
                .rosters
                .iter()
                .map(|(roster, fold)| {
                    (
                        *roster,
                        RosterHistory {
                            events: fold.events.clone(),
                            last_input: fold.inputs.last_key_value().map(|(_, id)| *id),
                        },
                    )
                })
                .collect(),
        }
    }
}

struct CachedLauncher {
    prefix: CommittedPrefix,
    fold: LauncherFold,
    history: Arc<LauncherHistory>,
}

/// One disposable current prefix, no historical branch cache. Snapshot rows
/// share immutable payloads with the fold and with older admitted snapshots.
#[derive(Default)]
pub(super) struct LauncherHistoryCache(Option<CachedLauncher>);

impl LauncherHistoryCache {
    pub(super) fn cached(&self, at: ContextAnchor) -> Option<Arc<LauncherHistory>> {
        self.0
            .as_ref()
            .filter(|entry| entry.prefix.anchor == at)
            .map(|entry| Arc::clone(&entry.history))
    }

    pub(super) fn read(
        &mut self,
        timeline: &SessionTimeline,
        at: ContextAnchor,
    ) -> Result<Arc<LauncherHistory>, TimelineError> {
        let delta =
            timeline.read_projection_prefix(at, self.0.as_ref().map(|entry| entry.prefix))?;
        // If a publish fails, do not retain a partly updated fold. The previous
        // published snapshot is immutable and remains valid for its own fence.
        let mut fold = if delta.extends {
            self.0.take().expect("certified cached prefix").fold
        } else {
            self.0 = None;
            LauncherFold::default()
        };
        for fact in delta.facts {
            fold.observe(fact)?;
        }
        let history = Arc::new(fold.publish());
        self.0 = Some(CachedLauncher {
            prefix: delta.prefix,
            fold,
            history: Arc::clone(&history),
        });
        Ok(history)
    }
}

fn participants_of(
    fact: &TimelineFact,
    history: &ParticipantHistory,
) -> Option<Arc<BTreeSet<ConversationSpeaker>>> {
    let draft = &fact.draft;
    if !matches!(
        draft.kind,
        EventKind::PlayerMessage | EventKind::CharacterMessage
    ) {
        return None;
    }
    let participants = draft
        .payload
        .get("message")
        .and_then(|v| v.get("participants"))
        .and_then(serde_json::Value::as_array)
        .and_then(|values| {
            values
                .iter()
                .map(|value| match value.as_str()? {
                    "player" => Some(ConversationSpeaker::Player),
                    character => CharacterId::parse(character).map(ConversationSpeaker::Character),
                })
                .collect::<Option<BTreeSet<_>>>()
        })
        .filter(|values| !values.is_empty());
    participants.map(Arc::new).or_else(|| {
        let reply_to = draft.payload.get("reply_to")?.as_str()?;
        let id = EventId(uuid::Uuid::parse_str(reply_to).ok()?);
        history.get_shared(&id).cloned()
    })
}
