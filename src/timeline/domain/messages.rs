use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};

use crate::identity::{CharacterId, EventId, RequestId};

use super::{
    TimelineMessagePart, character_view,
    model::{EventKind, KnownEvent, TimelineFact},
    parse_message_content,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageRole {
    User,
    Assistant,
    System,
}

/// The character's semantic message; the message fields are application data,
/// not a provider-specific projection or another authoritative event store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectedMessage {
    pub event_id: EventId,
    pub request_id: Option<RequestId>,
    pub kind: EventKind,
    pub message_id: String,
    pub external_message_id: Option<String>,
    pub sequence: u64,
    pub learned_at: u64,
    pub occurred_at_unix_ms: u64,
    pub role: MessageRole,
    pub speaker: Option<String>,
    pub content: String,
    pub fields: Map<String, Value>,
}

fn projected_text(content: &Value) -> String {
    if let Some(text) = crate::timeline::conversation::spoken_text(content) {
        return text;
    }
    parse_message_content(content)
        .ok()
        .map(|parts| {
            parts
                .into_iter()
                .filter_map(|part| match part {
                    TimelineMessagePart::Text { text } => Some(text),
                    _ => None,
                })
                .map(|text| text.trim().to_owned())
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default()
}

fn record(fact: &TimelineFact, learned_at: u64, observer: Option<CharacterId>) -> Option<ProjectedMessage> {
    let draft = &fact.draft;
    if draft.actor_audience.is_some() {
        return None;
    }
    let role = match draft.kind {
        EventKind::PlayerMessage | EventKind::CharacterObservation => MessageRole::User,
        EventKind::CharacterMessage => {
            if observer.is_none() || draft.actor.as_deref().and_then(CharacterId::parse) == observer
            {
                MessageRole::Assistant
            } else {
                MessageRole::User
            }
        }
        EventKind::SessionNote | EventKind::ReminderToolResult => MessageRole::System,
        _ => return None,
    };
    let mut fields = draft
        .payload
        .get("message")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(content) = draft.payload.get("content") {
        fields.insert("content".into(), content.clone());
    }
    let message_id = draft
        .payload
        .get("message_id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .unwrap_or_default();
    let message_id = if message_id.is_empty() {
        draft.id.0.to_string()
    } else {
        message_id.to_owned()
    };
    let speaker = if draft.kind == EventKind::CharacterObservation {
        Some("World".to_string())
    } else {
        draft.actor.clone()
    };
    let content = fields
        .get("content")
        .map(projected_text)
        .unwrap_or_default();
    Some(ProjectedMessage {
        event_id: draft.id,
        request_id: draft
            .payload
            .get("request_id")
            .and_then(Value::as_str)
            .and_then(|id| uuid::Uuid::parse_str(id).ok())
            .map(RequestId),
        kind: draft.kind,
        message_id,
        external_message_id: draft.external_message_id.clone(),
        sequence: fact.sequence,
        learned_at,
        occurred_at_unix_ms: draft.occurred_at_unix_ms,
        role,
        speaker,
        content,
        fields,
    })
}

/// A deterministic fold of only the knowledge available to one character.
/// This is a disposable read model, never an authority for world state.
#[derive(Debug, Clone)]
pub struct CharacterMessageProjection {
    character: CharacterId,
    fold: MessageFold,
}

#[derive(Debug, Clone, Default)]
struct MessageFold {
    seen: HashSet<EventId>,
    known: HashMap<EventId, ProjectedMessage>,
    visible: HashMap<EventId, ProjectedMessage>,
    hidden: HashSet<EventId>,
    revisions: HashMap<EventId, Map<String, Value>>,
}

impl MessageFold {
    fn observe(&mut self, fact: &TimelineFact, learned_at: u64, observer: Option<CharacterId>) {
        let draft = &fact.draft;
        let direct = observer.is_none_or(|character| draft.observers.contains(&character) && learned_at == fact.sequence);
        if observer.is_some() && direct && draft.kind == EventKind::CharacterContextReset {
            self.seen.clear();
            self.known.clear();
            self.visible.clear();
            self.hidden.clear();
            self.revisions.clear();
        }
        if !self.seen.insert(draft.id) {
            return;
        }
        if let Some(mut entry) = record(fact, learned_at, observer) {
            if let Some(changes) = self.revisions.get(&draft.id) {
                for (field, value) in changes {
                    entry.fields.insert(field.clone(), value.clone());
                }
                entry.content = entry
                    .fields
                    .get("content")
                    .map(projected_text)
                    .unwrap_or_default();
            }
            self.known.insert(draft.id, entry.clone());
            if !self.hidden.contains(&draft.id) {
                self.visible.insert(draft.id, entry);
            }
        } else if direct && draft.kind == EventKind::MessageHidden {
            if let Some(ids) = draft.payload.get("event_ids").and_then(Value::as_array) {
                for id in ids {
                    if let Some(id) = id.as_str().and_then(|id| uuid::Uuid::parse_str(id).ok()) {
                        self.hidden.insert(EventId(id));
                        self.visible.remove(&EventId(id));
                    }
                }
            }
        } else if direct
            && matches!(
                draft.kind,
                EventKind::MessageRevised | EventKind::MessageRestored
            )
            && let Some(target) = draft
                .payload
                .get("event_id")
                .and_then(Value::as_str)
                .and_then(|id| uuid::Uuid::parse_str(id).ok())
        {
            let target = EventId(target);
            if draft.kind == EventKind::MessageRevised
                && let Some(changes) = draft.payload.get("message").and_then(Value::as_object)
            {
                self.revisions
                    .entry(target)
                    .or_default()
                    .extend(changes.clone());
                if let Some(original) = self.known.get_mut(&target) {
                    for (field, value) in changes {
                        original.fields.insert(field.clone(), value.clone());
                    }
                    original.content = original
                        .fields
                        .get("content")
                        .map(projected_text)
                        .unwrap_or_default();
                }
            }
            self.hidden.remove(&target);
            if let Some(original) = self.known.get(&target) {
                self.visible.insert(target, original.clone());
            }
        }
    }

    fn ordered(&self) -> Vec<&ProjectedMessage> {
        let mut messages: Vec<_> = self.visible.values().collect();
        messages.sort_by_key(|item| (item.learned_at, item.sequence));
        messages
    }

    fn messages(&self) -> Vec<ProjectedMessage> {
        self.ordered().into_iter().cloned().collect()
    }
}

impl CharacterMessageProjection {
    pub fn new(character: CharacterId) -> Self {
        Self { character, fold: MessageFold::default() }
    }

    pub fn observe(&mut self, item: &KnownEvent) {
        self.fold.observe(&item.fact, item.learned_at, Some(self.character));
    }

    pub fn observer(&self) -> CharacterId { self.character }

    pub fn count(&self) -> usize { self.fold.visible.len() }

    pub fn contains(&self, message_id: &str) -> bool {
        self.fold.visible.values().any(|message| message.message_id == message_id)
    }

    pub fn messages(&self) -> Vec<ProjectedMessage> { self.fold.messages() }

    pub fn page(&self, limit: usize, offset: usize) -> Vec<ProjectedMessage> {
        let entries = self.fold.ordered();
        let end = entries.len().saturating_sub(offset);
        let start = end.saturating_sub(limit);
        entries[start..end].iter().map(|item| (*item).clone()).collect()
    }
}

/// Privileged chronological read model for the launcher, never for model prompts.
/// Explicit message revisions/hides are reflected; resets and knowledge changes
/// affect character context only, not the user's record of the conversation.
pub(crate) fn launcher_messages(facts: &[TimelineFact]) -> Vec<ProjectedMessage> {
    let mut fold = MessageFold::default();
    for fact in facts { fold.observe(fact, fact.sequence, None); }
    fold.messages()
}

pub fn character_messages(facts: &[TimelineFact], character: CharacterId) -> Vec<ProjectedMessage> {
    let mut projection = CharacterMessageProjection::new(character);
    for item in character_view(facts, character) {
        projection.observe(&item);
    }
    projection.messages()
}

#[cfg(test)]
mod launcher_tests {
    use super::*;
    use crate::timeline::{conversation::{ConversationAudience, ConversationMessage, ConversationSpeaker}, domain::{BranchId, SessionId, EventDraft}, message_actions::MessageAction};

    #[test]
    fn launcher_chronology_does_not_change_character_knowledge() {
        let a=CharacterId::Crazy;let b=CharacterId::Kind;
        let branch=BranchId::new();let session=SessionId::new();
        let mut facts=Vec::new();
        let mut push=|draft:EventDraft| {let id=draft.id;facts.push(TimelineFact{session_id:session,branch_id:branch,sequence:facts.len() as u64+1,draft});id};
        let mut first=ConversationMessage::new("private-a",ConversationSpeaker::Player,serde_json::json!("First"),[a]);first.audience=ConversationAudience::player_to(a);
        let first=push(first.into_draft().unwrap());
        let mut second=ConversationMessage::new("private-b",ConversationSpeaker::Player,serde_json::json!("Second"),[b]);second.audience=ConversationAudience::player_to(b);
        let second=push(second.into_draft().unwrap());
        let mut reply=ConversationMessage::new("reply-b",ConversationSpeaker::Character(b),serde_json::json!("Response"),[b]);reply.reply_to=Some(second);
        let reply=push(reply.into_draft().unwrap());
        let mut reset=EventDraft::new(EventKind::CharacterContextReset);reset.observers.insert(a);push(reset);
        let hide=MessageAction::Hide{targets:vec![second]}.into_draft(EventId::new(),b);push(hide);
        assert!(character_messages(&facts,a).is_empty());
        assert!(character_messages(&facts,b).iter().all(|m|m.event_id!=first&&m.event_id!=second));
        let messages=launcher_messages(&facts);
        assert_eq!(messages.iter().map(|m|m.event_id).collect::<Vec<_>>(),vec![first,reply]);
        assert_eq!(messages[1].role,MessageRole::Assistant);
        let last=MessageAction::Restore{target:second}.into_draft(EventId::new(),b);
        facts.push(TimelineFact{session_id:session,branch_id:branch,sequence:facts.len() as u64+1,draft:last});
        assert_eq!(launcher_messages(&facts).iter().map(|m|m.event_id).collect::<Vec<_>>(),vec![first,second,reply]);
    }
}
