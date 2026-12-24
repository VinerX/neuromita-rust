use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use serde_json::{Map, Value};

use crate::{
    identity::{CharacterId, EventId, RequestId},
    timeline::EventSet,
};

use super::{
    TimelineMessagePart, character_view,
    model::{EventKind, KnownEvent, TimelineFact},
    parse_message_content,
};

impl super::EventDraft {
    fn request_reference(&self, field: &str) -> Option<RequestId> {
        self.payload
            .get(field)
            .and_then(Value::as_str)
            .and_then(|id| uuid::Uuid::parse_str(id).ok())
            .map(RequestId)
    }

    pub(crate) fn request_id(&self) -> Option<RequestId> {
        self.request_reference("request_id")
    }

    pub(crate) fn diagnostic_request_id(&self) -> Option<RequestId> {
        self.request_reference("diagnostic_request_id")
    }
}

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
    pub diagnostic_request_id: Option<RequestId>,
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

impl ProjectedMessage {
    pub(crate) fn is_frame_sequence(&self) -> bool {
        self.kind == EventKind::CharacterObservation
            && self.fields.get("provenance").is_some_and(|origin| {
                origin["representation"] == "sequence"
                    && matches!(
                        origin["source"].as_str(),
                        Some("mita_camera" | "tv_observer")
                    )
            })
    }

    pub(crate) fn image_description(&self) -> Option<String> {
        let clean = |value: &Value| {
            let text = value
                .as_str()?
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            (!text.is_empty()).then_some(text)
        };
        if let Some(map) = self
            .fields
            .get("image_descriptions")
            .and_then(Value::as_object)
        {
            let preferred = ["manual", "detailed", "normal", "brief"];
            if let Some(text) = preferred
                .iter()
                .filter_map(|key| map.get(*key))
                .chain(map.values())
                .find_map(clean)
            {
                return Some(text);
            }
        }
        self.fields.get("image_description").and_then(clean)
    }

    pub fn diagnostic_request(&self) -> Option<RequestId> {
        self.diagnostic_request_id.or(self.request_id)
    }

    pub(crate) fn unity_action_receipt(&self) -> Option<&Value> {
        (self.kind == EventKind::CharacterObservation)
            .then(|| self.fields.get("unity_action_receipt"))
            .flatten()
    }
}

/// The host binds a caption to one visible image or one ordered camera/TV observation.
#[derive(Debug, Clone, PartialEq)]
pub struct ImageDescriptionTarget {
    pub(crate) event: EventId,
    content: Value,
}

impl ImageDescriptionTarget {
    pub(crate) fn capture(message: &ProjectedMessage) -> Option<Self> {
        if message.image_description().is_some() {
            return None;
        }
        Self::for_edit(message)
    }

    pub(crate) fn for_edit(message: &ProjectedMessage) -> Option<Self> {
        if !matches!(
            message.kind,
            EventKind::PlayerMessage | EventKind::CharacterObservation
        ) {
            return None;
        }
        let content = message.fields.get("content")?;
        let parts = parse_message_content(content).ok()?;
        let mut media = parts.iter().filter(|part| part.asset().is_some());
        if !matches!(media.next(), Some(TimelineMessagePart::Image { .. }))
            || media.any(|part| {
                !message.is_frame_sequence() || !matches!(part, TimelineMessagePart::Image { .. })
            })
        {
            return None;
        }
        Some(Self {
            event: message.event_id,
            content: content.clone(),
        })
    }

    pub(crate) fn revision(&self, description: String) -> Map<String, Value> {
        Map::from_iter([
            ("content".into(), self.content.clone()),
            ("image_description".into(), Value::String(description)),
        ])
    }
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

fn message_role(fact: &TimelineFact, observer: Option<CharacterId>) -> Option<MessageRole> {
    let draft = &fact.draft;
    Some(match draft.kind {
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
    })
}

trait MessagePayload: Sized {
    const MATERIALIZED: bool;
    fn record(fact: &TimelineFact, learned_at: u64, role: MessageRole) -> Self;
    fn revise(&mut self, changes: &Map<String, Value>);
}

impl MessagePayload for () {
    const MATERIALIZED: bool = false;
    fn record(_: &TimelineFact, _: u64, _: MessageRole) -> Self {}
    fn revise(&mut self, _: &Map<String, Value>) {}
}

impl<P: MessagePayload + Clone> MessagePayload for Arc<P> {
    const MATERIALIZED: bool = P::MATERIALIZED;

    fn record(fact: &TimelineFact, learned_at: u64, role: MessageRole) -> Self {
        Arc::new(P::record(fact, learned_at, role))
    }

    fn revise(&mut self, changes: &Map<String, Value>) {
        Arc::make_mut(self).revise(changes);
    }
}

fn merge_revision(fields: &mut Map<String, Value>, changes: &Map<String, Value>) {
    // A replacement attachment cannot inherit metadata from a previous frame.
    if changes.contains_key("content") {
        fields.remove("image_description");
        fields.remove("image_descriptions");
    }
    fields.extend(changes.clone());
}

impl MessagePayload for ProjectedMessage {
    const MATERIALIZED: bool = true;

    fn record(fact: &TimelineFact, learned_at: u64, role: MessageRole) -> Self {
        let draft = &fact.draft;
        let mut fields = draft
            .payload
            .get("message")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        if let Some(content) = draft.payload.get("content") {
            fields.insert("content".into(), content.clone());
        }
        if draft.kind == EventKind::CharacterObservation
            && let Some(receipt) = draft.payload.get("unity_action_receipt")
        {
            fields.insert("unity_action_receipt".into(), receipt.clone());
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
        ProjectedMessage {
            event_id: draft.id,
            request_id: draft.request_id(),
            diagnostic_request_id: draft.diagnostic_request_id(),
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
        }
    }

    fn revise(&mut self, changes: &Map<String, Value>) {
        merge_revision(&mut self.fields, changes);
        self.content = self
            .fields
            .get("content")
            .map(projected_text)
            .unwrap_or_default();
    }
}

/// A deterministic fold of only the knowledge available to one character.
/// This is a disposable read model, never an authority for world state.
#[derive(Debug, Clone)]
pub struct CharacterMessageProjection {
    character: CharacterId,
    fold: MessageFold<ProjectedMessage>,
}

#[derive(Debug, Clone)]
struct MessageFold<P, S = HashSet<EventId>> {
    seen: HashSet<EventId>,
    known: HashMap<EventId, P>,
    visible: S,
    hidden: HashSet<EventId>,
    revisions: HashMap<EventId, Map<String, Value>>,
}

impl<P, S: Default> Default for MessageFold<P, S> {
    fn default() -> Self {
        Self {
            seen: HashSet::new(),
            known: HashMap::new(),
            visible: S::default(),
            hidden: HashSet::new(),
            revisions: HashMap::new(),
        }
    }
}

trait Visibility: Default {
    fn clear(&mut self);
    fn contains(&self, id: &EventId) -> bool;
    fn insert(&mut self, id: EventId) -> bool;
    fn remove(&mut self, id: &EventId) -> bool;
}
impl Visibility for HashSet<EventId> {
    fn clear(&mut self) {
        HashSet::clear(self);
    }
    fn contains(&self, id: &EventId) -> bool {
        HashSet::contains(self, id)
    }
    fn insert(&mut self, id: EventId) -> bool {
        HashSet::insert(self, id)
    }
    fn remove(&mut self, id: &EventId) -> bool {
        HashSet::remove(self, id)
    }
}
impl Visibility for EventSet {
    fn clear(&mut self) {
        EventSet::clear(self);
    }
    fn contains(&self, id: &EventId) -> bool {
        EventSet::contains(self, id)
    }
    fn insert(&mut self, id: EventId) -> bool {
        EventSet::insert(self, id)
    }
    fn remove(&mut self, id: &EventId) -> bool {
        EventSet::remove(self, id)
    }
}

impl<P: MessagePayload, S: Visibility> MessageFold<P, S> {
    fn observe(
        &mut self,
        fact: &TimelineFact,
        learned_at: u64,
        observer: Option<CharacterId>,
    ) -> bool {
        self.observe_changes(fact, learned_at, observer, |_, _, _| {})
    }

    // Each visible row removal is emitted before its payload changes; insertion
    // is emitted after reconciliation. Context reset is observer-only and its
    // identity projection consumes the set itself, not these notifications.
    fn observe_changes(
        &mut self,
        fact: &TimelineFact,
        learned_at: u64,
        observer: Option<CharacterId>,
        mut changed: impl FnMut(EventId, &P, bool),
    ) -> bool {
        let draft = &fact.draft;
        let direct = observer.is_none_or(|character| {
            draft.observers.contains(&character) && learned_at == fact.sequence
        });
        let global_reset = draft.kind == EventKind::CharacterContextReset
            && draft.payload.get("all_characters").and_then(Value::as_bool) == Some(true)
            && CharacterId::ALL
                .iter()
                .all(|id| draft.observers.contains(id));
        if direct
            && draft.kind == EventKind::CharacterContextReset
            && (observer.is_some() || global_reset)
        {
            if observer.is_none() {
                for (id, message) in &self.known {
                    if self.visible.contains(id) {
                        changed(*id, message, false);
                    }
                }
            }
            self.seen.clear();
            self.known.clear();
            self.visible.clear();
            self.hidden.clear();
            self.revisions.clear();
        }
        if !self.seen.insert(draft.id) {
            return false;
        }
        if let Some(role) = message_role(fact, observer) {
            let mut entry = P::record(fact, learned_at, role);
            if let Some(changes) = self.revisions.get(&draft.id) {
                entry.revise(changes);
            }
            self.known.insert(draft.id, entry);
            if !self.hidden.contains(&draft.id) && self.visible.insert(draft.id) {
                changed(draft.id, &self.known[&draft.id], true);
            }
            return true;
        } else if direct && draft.kind == EventKind::MessageHidden {
            if let Some(ids) = draft.payload.get("event_ids").and_then(Value::as_array) {
                for id in ids {
                    if let Some(id) = id.as_str().and_then(|id| uuid::Uuid::parse_str(id).ok()) {
                        self.hidden.insert(EventId(id));
                        if self.visible.remove(&EventId(id)) {
                            changed(EventId(id), &self.known[&EventId(id)], false);
                        }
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
            let mut revised = false;
            if P::MATERIALIZED
                && draft.kind == EventKind::MessageRevised
                && let Some(changes) = draft.payload.get("message").and_then(Value::as_object)
            {
                merge_revision(self.revisions.entry(target).or_default(), changes);
                if let Some(original) = self.known.get_mut(&target) {
                    if self.visible.contains(&target) {
                        changed(target, original, false);
                    }
                    original.revise(changes);
                    revised = true;
                }
            }
            self.hidden.remove(&target);
            if let Some(original) = self.known.get(&target) {
                if self.visible.insert(target) || revised {
                    changed(target, original, true);
                }
            }
        }
        false
    }
}

impl MessageFold<ProjectedMessage> {
    fn ordered(&self) -> Vec<&ProjectedMessage> {
        let mut messages: Vec<_> = self.visible.iter().map(|id| &self.known[id]).collect();
        messages.sort_by_key(|item| (item.learned_at, item.sequence));
        messages
    }

    fn messages(&self) -> Vec<ProjectedMessage> {
        self.ordered().into_iter().cloned().collect()
    }

    fn into_messages(self) -> Vec<ProjectedMessage> {
        let Self { known, visible, .. } = self;
        let mut messages: Vec<_> = known
            .into_iter()
            .filter_map(|(id, message)| visible.contains(&id).then_some(message))
            .collect();
        messages.sort_by_key(|item| (item.learned_at, item.sequence));
        messages
    }
}

impl CharacterMessageProjection {
    pub fn new(character: CharacterId) -> Self {
        Self {
            character,
            fold: MessageFold::default(),
        }
    }

    pub fn observe(&mut self, item: &KnownEvent) {
        self.fold
            .observe(&item.fact, item.learned_at, Some(self.character));
    }

    pub fn observer(&self) -> CharacterId {
        self.character
    }

    pub fn count(&self) -> usize {
        self.fold.visible.len()
    }

    pub fn contains(&self, message_id: &str) -> bool {
        self.fold
            .visible
            .iter()
            .any(|id| self.fold.known[id].message_id == message_id)
    }

    pub fn message_by_event(&self, id: EventId) -> Option<&ProjectedMessage> {
        self.fold
            .visible
            .contains(&id)
            .then(|| &self.fold.known[&id])
    }

    pub(crate) fn restrict_images(&mut self, allowed: impl Fn(&ProjectedMessage) -> bool) {
        for id in &self.fold.visible {
            let Some(message) = self.fold.known.get_mut(id) else {
                continue;
            };
            let Some(parts) = message.fields.get("content").and_then(Value::as_array) else {
                continue;
            };
            if !parts.iter().any(|part| part["type"] == "image") || allowed(message) {
                continue;
            }
            let mut filtered: Vec<_> = parts
                .iter()
                .filter(|part| part["type"] != "image")
                .cloned()
                .collect();
            filtered.push(serde_json::json!({"type": "text", "text": "[Image withheld by source permissions]"}));
            let content = Value::Array(filtered);
            message.content = projected_text(&content);
            message.fields.insert("content".into(), content);
        }
    }

    pub fn messages(&self) -> Vec<ProjectedMessage> {
        self.fold.messages()
    }

    pub fn page(&self, limit: usize, offset: usize) -> Vec<ProjectedMessage> {
        let entries = self.fold.ordered();
        let end = entries.len().saturating_sub(offset);
        let start = end.saturating_sub(limit);
        entries[start..end]
            .iter()
            .map(|item| (*item).clone())
            .collect()
    }
}

/// Incremental identity-only view of the same observer message fold. Callers
/// must admit knowledge in exactly the canonical learned order.
#[derive(Default)]
pub(crate) struct MessageIdentityProjection {
    fold: MessageFold<(), EventSet>,
}

impl MessageIdentityProjection {
    pub(crate) fn observe(&mut self, character: CharacterId, item: &KnownEvent) {
        self.fold
            .observe(&item.fact, item.learned_at, Some(character));
    }

    pub(crate) fn visible(&self) -> &EventSet {
        &self.fold.visible
    }
}

/// Identity-only view of the same observer message fold. No body or field copies.
pub(crate) fn character_visible_message_ids(
    character: CharacterId,
    known: &[KnownEvent],
) -> EventSet {
    let mut projection = MessageIdentityProjection::default();
    for item in known {
        projection.observe(character, item);
    }
    projection.fold.visible
}

/// The incremental launcher uses the same visibility/revision fold. Published
/// rows share immutable payloads; a revision copy-on-writes only its target.
#[derive(Default)]
pub(crate) struct LauncherMessageProjection {
    fold: MessageFold<Arc<ProjectedMessage>>,
    chronological: crate::timeline::MessageHistory,
}

fn launcher_displays(fact: &TimelineFact) -> bool {
    fact.draft.kind != EventKind::CharacterObservation
        || !fact.draft.payload.contains_key("unity_action_receipt")
}

impl LauncherMessageProjection {
    pub(crate) fn observe(
        &mut self,
        fact: &TimelineFact,
        changed: impl FnMut(EventId, &Arc<ProjectedMessage>, bool),
    ) {
        if !launcher_displays(fact) {
            return;
        }
        let mut changed = changed;
        let chronological = &mut self.chronological;
        self.fold
            .observe_changes(fact, fact.sequence, None, |event, message, added| {
                if added {
                    chronological.insert_visible(Arc::clone(message));
                } else {
                    chronological.remove_visible(message);
                }
                changed(event, message, added);
            });
    }

    pub(crate) fn is_visible(&self, event: &EventId) -> bool {
        self.fold.visible.contains(event)
    }

    pub(crate) fn messages(&self) -> crate::timeline::MessageHistory {
        self.chronological.clone()
    }
}

/// Privileged chronological read model for the launcher, never for model prompts.
/// Personal resets preserve chronology. An explicit all-character reset clears it.
pub(crate) fn launcher_messages(facts: &[TimelineFact]) -> Vec<ProjectedMessage> {
    let mut fold = MessageFold::default();
    for fact in facts.iter().filter(|fact| launcher_displays(fact)) {
        fold.observe(fact, fact.sequence, None);
    }
    fold.into_messages()
}

pub fn character_messages(facts: &[TimelineFact], character: CharacterId) -> Vec<ProjectedMessage> {
    let mut projection = CharacterMessageProjection::new(character);
    for item in character_view(facts, character) {
        projection.observe(&item);
    }
    projection.fold.into_messages()
}

#[cfg(test)]
mod launcher_tests {
    use super::*;
    use crate::timeline::{
        conversation::{ConversationAudience, ConversationMessage, ConversationSpeaker},
        domain::{BranchId, EventDraft, SessionId},
        message_actions::MessageAction,
    };

    #[test]
    fn unity_receipt_stays_in_character_context_without_a_chat_bubble() {
        let character = CharacterId::Kind;
        let session_id = SessionId::new();
        let branch_id = BranchId::new();
        let observation = |sequence, content, receipt| {
            let mut draft = EventDraft::new(EventKind::CharacterObservation);
            draft.actor = Some(character.to_string());
            draft.observers.insert(character);
            draft
                .payload
                .insert("content".into(), serde_json::json!(content));
            if receipt {
                draft.payload.insert(
                    "unity_action_receipt".into(),
                    serde_json::json!({"field": "animations", "status": "completed"}),
                );
            }
            TimelineFact {
                session_id,
                branch_id,
                sequence,
                draft,
            }
        };
        let facts = [
            observation(1, "The player rang the doorbell.", false),
            observation(2, "Unity action execution receipt", true),
        ];
        let ordinary = facts[0].draft.id;
        let receipt = facts[1].draft.id;

        assert_eq!(
            launcher_messages(&facts)
                .iter()
                .map(|message| message.event_id)
                .collect::<Vec<_>>(),
            [ordinary]
        );
        let mut chronological = LauncherMessageProjection::default();
        let mut added = Vec::new();
        for fact in &facts {
            chronological.observe(fact, |event, _, visible| {
                if visible {
                    added.push(event);
                }
            });
        }
        assert_eq!(added, [ordinary]);
        assert!(!chronological.is_visible(&receipt));
        assert!(
            character_messages(&facts, character)
                .iter()
                .any(|message| message.event_id == receipt)
        );
    }

    #[test]
    fn launcher_chronology_does_not_change_character_knowledge() {
        let a = CharacterId::Crazy;
        let b = CharacterId::Kind;
        let branch = BranchId::new();
        let session = SessionId::new();
        let mut facts = Vec::new();
        let mut push = |draft: EventDraft| {
            let id = draft.id;
            facts.push(TimelineFact {
                session_id: session,
                branch_id: branch,
                sequence: facts.len() as u64 + 1,
                draft,
            });
            id
        };
        let mut first = ConversationMessage::new(
            "private-a",
            ConversationSpeaker::Player,
            serde_json::json!("First"),
            [a],
        );
        first.audience = ConversationAudience::player_to(a);
        let first = push(first.into_draft().unwrap());
        let mut second = ConversationMessage::new(
            "private-b",
            ConversationSpeaker::Player,
            serde_json::json!("Second"),
            [b],
        );
        second.audience = ConversationAudience::player_to(b);
        let second = push(second.into_draft().unwrap());
        let mut reply = ConversationMessage::new(
            "reply-b",
            ConversationSpeaker::Character(b),
            serde_json::json!("Response"),
            [b],
        );
        reply.reply_to = Some(second);
        let reply = push(reply.into_draft().unwrap());
        let mut reset = EventDraft::new(EventKind::CharacterContextReset);
        reset.observers.insert(a);
        push(reset);
        let hide = MessageAction::Hide {
            targets: vec![second],
        }
        .into_draft(EventId::new(), b);
        push(hide);
        assert!(character_messages(&facts, a).is_empty());
        assert!(
            character_messages(&facts, b)
                .iter()
                .all(|m| m.event_id != first && m.event_id != second)
        );
        let messages = launcher_messages(&facts);
        assert_eq!(
            messages.iter().map(|m| m.event_id).collect::<Vec<_>>(),
            vec![first, reply]
        );
        assert_eq!(messages[1].role, MessageRole::Assistant);
        let last = MessageAction::Restore { target: second }.into_draft(EventId::new(), b);
        facts.push(TimelineFact {
            session_id: session,
            branch_id: branch,
            sequence: facts.len() as u64 + 1,
            draft: last,
        });
        assert_eq!(
            launcher_messages(&facts)
                .iter()
                .map(|m| m.event_id)
                .collect::<Vec<_>>(),
            vec![first, second, reply]
        );
    }
}
