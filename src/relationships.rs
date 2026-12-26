//! A private, directed relationship belongs to the accepted reply and its cause.
use crate::{
    character::CharacterContext,
    identity::{CharacterId, EventId},
    memory::{CharacterMemories, MemoryId, MemoryIsland, MemoryKind},
    timeline::{
        domain::{
            ActorKey, CausalRelation, EventDraft, EventKind, KnownEvent, MessageRole, TimelineError,
        },
        selection::TimelineTurn,
        view::MitaView,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use uuid::Uuid;

const ACTIONS: &[&str] = &[
    "hug",
    "patting",
    "hold_hands",
    "walk_hand_player",
    "walk_hand_mita",
    "walk_arm_player",
    "hand_chain",
    "follow_player",
    "meal",
    "give_item",
];

pub(crate) const CAPABILITY: &str = "relationships.player.v1";
const LABEL_LIMIT: usize = 40;
const SUMMARY_LIMIT: usize = 350;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    Allow,
    Once,
    Deny,
    #[default]
    Ask,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimedDecision {
    pub decision: Permission,
    pub seconds: u16,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlayerPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub carry: Option<Permission>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub permissions: BTreeMap<String, Permission>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub temporary: BTreeMap<String, TimedDecision>,
}

impl PlayerPatch {
    pub(crate) fn valid(&self) -> bool {
        fn bounded(s: &str, max: usize) -> bool {
            !s.trim().is_empty()
                && s.trim() == s
                && s.chars().count() <= max
                && !s.chars().any(char::is_control)
        }
        self != &Self::default()
            && self
                .permissions
                .keys()
                .all(|key| ACTIONS.contains(&key.as_str()))
            && self.temporary.iter().all(|(key, rule)| {
                rule.seconds > 0
                    && rule.decision != Permission::Once
                    && if key == "carry" {
                        self.carry.is_none()
                    } else {
                        ACTIONS.contains(&key.as_str()) && !self.permissions.contains_key(key)
                    }
            })
            && self
                .label
                .as_deref()
                .is_none_or(|s| bounded(s, LABEL_LIMIT) && !s.contains(['<', '>']))
            && self
                .summary
                .as_deref()
                .is_none_or(|s| bounded(s, SUMMARY_LIMIT))
    }

    fn set(&mut self, action: &str, value: Permission) {
        if action == "carry" {
            self.carry = Some(value);
        } else {
            self.permissions.insert(action.to_owned(), value);
        }
    }

    fn decisions(&self) -> impl Iterator<Item = (&str, Permission)> {
        self.permissions
            .iter()
            .map(|(key, value)| (key.as_str(), *value))
            .chain(self.carry.map(|value| ("carry", value)))
    }

    fn apply(&mut self, patch: &Self) {
        if let Some(label) = &patch.label {
            self.label = Some(label.clone());
        }
        if let Some(summary) = &patch.summary {
            self.summary = Some(summary.clone());
        }
        self.permissions.extend(patch.permissions.clone());
        if let Some(carry) = patch.carry {
            self.carry = Some(carry);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct IslandSource {
    id: MemoryId,
    revision: u64,
}

impl IslandSource {
    pub(crate) fn active(book: &CharacterMemories, now: u64) -> Option<Self> {
        let id = book
            .islands_at(now)
            .into_iter()
            .find(|r| r.kind == MemoryKind::Island(MemoryIsland::Relationship))?
            .id;
        Some(Self {
            id,
            revision: book.source_revision(id)?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct Window {
    decision: Permission,
    start_ms: u64,
    until_ms: u64,
}

impl Window {
    fn override_at(&self, now: Option<u64>) -> Option<Permission> {
        match now {
            Some(ms) if ms >= self.until_ms => None,
            Some(ms) if ms >= self.start_ms => Some(self.decision),
            _ => Some(Permission::Deny),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PlayerProjection {
    pub(crate) state: PlayerPatch,
    pub(crate) initial_source: Option<IslandSource>,
    pub(crate) grants: BTreeMap<String, EventId>,
    pub(crate) time_ms: Option<u64>,
    windows: BTreeMap<String, Window>,
}

impl PlayerProjection {
    fn apply(&mut self, patch: &PlayerPatch, started: Option<u64>) {
        self.state.apply(patch);
        for (key, _) in patch.decisions() {
            self.windows.remove(key);
        }
        if let Some(start_ms) = started {
            for (key, rule) in &patch.temporary {
                self.windows.insert(
                    key.clone(),
                    Window {
                        decision: rule.decision,
                        start_ms,
                        until_ms: start_ms + 1000 * u64::from(rule.seconds),
                    },
                );
            }
        }
    }

    pub(crate) fn overridden(&self, key: &str, now: Option<u64>) -> bool {
        self.windows
            .get(key)
            .and_then(|window| window.override_at(now))
            .is_some()
    }

    fn effective(&self) -> PlayerPatch {
        let mut state = self.state.clone();
        for (key, window) in &self.windows {
            if let Some(value) = window.override_at(self.time_ms) {
                state.set(key, value);
            }
        }
        state
    }

    pub(crate) fn temporary_prompt(&self) -> Option<String> {
        let now = self.time_ms?;
        let remaining: Vec<_> = self
            .windows
            .iter()
            .filter(|(_, rule)| (rule.start_ms..rule.until_ms).contains(&now))
            .map(|(key, rule)| format!("{key}={}s", (rule.until_ms - now).div_ceil(1000)))
            .collect();
        (!remaining.is_empty())
            .then(|| format!("[Temporary decisions remaining] {}", remaining.join(", ")))
    }

    pub(crate) fn prompt(&self) -> String {
        let initial = if self.initial_source.is_some() {
            "First import: player facts from relationship island only. Never infer consent."
        } else {
            "Omit on neutral turns."
        };
        let timed = if self.time_ms.is_some() {
            " Or temporary.<action>={decision,seconds:1..65535} instead (no once)."
        } else {
            ""
        };
        let instructions = format!(
            "[Persistent State] {initial} Optional state_update.relationships.player: label (public,{LABEL_LIMIT}), summary (private,{SUMMARY_LIMIT}), carry (pickup), permissions ({}). allow/deny/ask/once (single use).{timed} Scores/coercion never grant consent. Current data: ",
            ACTIONS.join(",")
        );
        let mut state = self.effective();
        let mut data = serde_json::to_string(&state).expect("serializable player relationship");
        if instructions.chars().count() + data.chars().count() > 800 {
            // Reserve room for the exact decisions before shortening private prose.
            let summary = state.summary.take().unwrap_or_default();
            state.summary = Some(String::new());
            let fixed = serde_json::to_string(&state).expect("serializable player relationship");
            let mut remaining =
                800usize.saturating_sub(instructions.chars().count() + fixed.chars().count() + 1);
            let mut short = String::new();
            for c in summary.chars() {
                let cost = if matches!(c, '"' | '\\') { 2 } else { 1 };
                if cost > remaining {
                    break;
                }
                short.push(c);
                remaining -= cost;
            }
            state.summary = (!short.is_empty()).then(|| short + "…");
            data = serde_json::to_string(&state).expect("serializable player relationship");
        }
        instructions + &data
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateUpdate {
    pub relationships: RelationshipUpdate,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelationshipUpdate {
    pub player: PlayerPatch,
}

pub(crate) fn schema(timed: bool) -> Value {
    let decision = json!({"type":"string","enum":["allow","deny","ask","once"]});
    let actions: serde_json::Map<String, Value> = ACTIONS
        .iter()
        .map(|&name| (name.to_owned(), decision.clone()))
        .collect();
    let mut schema = json!({"type":"object","required":["relationships"],"properties":{
        "relationships":{"type":"object","required":["player"],"properties":{
            "player":{"type":"object","properties":{
                "label":{"type":"string","maxLength":LABEL_LIMIT},
                "summary":{"type":"string","maxLength":SUMMARY_LIMIT},
                "carry":decision,
                "permissions":{"type":"object","properties":actions}
            }}
        }}
    }});
    if timed {
        let rule = json!({"type":"object","required":["decision","seconds"],"properties":{
            "decision":{"type":"string","enum":["allow","deny","ask"]},
            "seconds":{"type":"integer","minimum":1,"maximum":65535}
        }});
        let keys: serde_json::Map<String, Value> = ACTIONS
            .iter()
            .copied()
            .chain(["carry"])
            .map(|name| (name.to_owned(), rule.clone()))
            .collect();
        schema["properties"]["relationships"]["properties"]["player"]["properties"]["temporary"] =
            json!({"type":"object","properties":keys});
    }
    schema
}

pub(crate) fn enabled(context: &CharacterContext) -> bool {
    context.character_id != CharacterId::GameMaster
        && context.runtime_context.as_ref().is_some_and(|runtime| {
            runtime.executor == crate::game_context::GameExecutor::Unity
                && runtime.hardcore_scope.is_none()
                && runtime.capabilities.iter().any(|c| c == CAPABILITY)
        })
        && matches!(context.focus.intent, crate::interaction::TurnIntent::Reply(id)
            if context.view.message_by_event(id).is_some_and(|message| message.kind == EventKind::PlayerMessage))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelationshipChange {
    version: u8,
    owner: ActorKey,
    pub(crate) cause: EventId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source: Option<IslandSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    started_ms: Option<u64>,
    player: PlayerPatch,
}

impl RelationshipChange {
    pub(crate) fn player(
        owner: ActorKey,
        cause: EventId,
        player: PlayerPatch,
        source: Option<IslandSource>,
        time_ms: Option<u64>,
    ) -> Self {
        Self {
            version: 1,
            owner,
            cause,
            source,
            started_ms: time_ms.filter(|_| !player.temporary.is_empty()),
            player,
        }
    }

    pub(crate) fn validate(&self) -> Result<(), TimelineError> {
        if self.version != 1
            || self.started_ms.is_some() == self.player.temporary.is_empty()
            || self
                .started_ms
                .is_some_and(|ms| ms > i64::MAX as u64 - 1000 * u64::from(u16::MAX))
            || !(self.player.valid()
                || self.source.is_some() && self.player == PlayerPatch::default())
        {
            return Err(TimelineError::Invalid("invalid relationship change"));
        }
        Ok(())
    }

    pub(crate) fn draft(
        &self,
        turn: TimelineTurn,
        reply: EventId,
    ) -> Result<EventDraft, TimelineError> {
        self.validate()?;
        if self.owner != turn.owner || turn.trigger != Some(self.cause) {
            return Err(TimelineError::Invalid("relationship scope mismatch"));
        }
        let mut draft = EventDraft::new(EventKind::CharacterRelationshipChanged);
        draft.actor = Some(turn.character.to_string());
        draft.observers.insert(turn.character);
        draft.links.push(crate::timeline::domain::CausalLink {
            relation: CausalRelation::CausedBy,
            event_id: reply,
        });
        draft.payload.insert("relationship".into(), json!(self));
        Ok(draft)
    }
}

pub(crate) fn project(
    known: &[KnownEvent],
    view: &MitaView,
    owner: ActorKey,
    source: Option<IslandSource>,
) -> Result<PlayerProjection, TimelineError> {
    let mut changes = Vec::new();
    if !known
        .iter()
        .any(|e| e.fact.draft.kind == EventKind::CharacterRelationshipChanged)
    {
        return Ok(PlayerProjection {
            state: PlayerPatch::default(),
            initial_source: source,
            ..Default::default()
        });
    }
    let mut receipts = std::collections::HashMap::new();
    for item in known {
        let draft = &item.fact.draft;
        if draft.kind == EventKind::CharacterMessage
            && item.fact.session_id == owner.session
            && crate::timeline::domain::accepted_reply_request(&item.fact, view.character())
                .is_some()
            && let Some(link) = draft
                .links
                .iter()
                .find(|l| l.relation == CausalRelation::ReplyTo)
        {
            receipts.insert(draft.id, link.event_id);
        }
    }
    for item in known {
        let draft = &item.fact.draft;
        if draft.kind != EventKind::CharacterRelationshipChanged
            || draft.actor.as_deref() != Some(view.character().as_str())
            || item.fact.session_id != owner.session
        {
            continue;
        }
        let change: RelationshipChange = serde_json::from_value(
            draft
                .payload
                .get("relationship")
                .cloned()
                .ok_or(TimelineError::Invalid("missing relationship"))?,
        )
        .map_err(|_| TimelineError::Invalid("malformed relationship"))?;
        change.validate()?;
        if change.owner != owner {
            continue;
        }
        let [link] = draft.links.as_slice() else {
            return Err(TimelineError::Invalid("relationship reply required"));
        };
        if link.relation != CausalRelation::CausedBy {
            return Err(TimelineError::Invalid("invalid relationship link"));
        }
        let Some(reply) = view.message_by_event(link.event_id) else {
            continue;
        };
        let Some(cause) = view.message_by_event(change.cause) else {
            continue;
        };
        if receipts.get(&link.event_id) == Some(&change.cause)
            && reply.role == MessageRole::Assistant
            && reply.request_id.is_some()
            && cause.kind == EventKind::PlayerMessage
            && cause.sequence < reply.sequence
            && reply.sequence < item.fact.sequence
        {
            changes.push((item.fact.sequence, draft.id, change));
        }
    }
    changes.sort_unstable_by_key(|(sequence, ..)| *sequence);
    let mut projection = PlayerProjection::default();
    let mut initialized = false;
    for (_, grant, change) in changes {
        if change.source.is_some() && change.source != source {
            continue;
        }
        initialized = true;
        for (key, value) in change.player.decisions() {
            if value == Permission::Once {
                projection.grants.insert(key.to_owned(), grant);
            } else {
                projection.grants.remove(key);
            }
        }
        projection.apply(&change.player, change.started_ms);
    }
    projection.initial_source = source.filter(|_| !initialized);
    Ok(projection)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PlayerAccess {
    version: u8,
    session: Uuid,
    branch: Uuid,
    generation: u64,
    owner: Uuid,
    revision: u64,
    label: Option<String>,
    carry: Permission,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    permissions: BTreeMap<String, Permission>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    timed: BTreeMap<String, Window>,
}

impl PlayerAccess {
    pub(crate) fn accepted(
        turn: TimelineTurn,
        revision: u64,
        mut projection: PlayerProjection,
        patch: Option<&PlayerPatch>,
    ) -> Self {
        if let Some(change) = patch {
            projection.apply(change, projection.time_ms);
        }
        // Old clients cannot enforce deadlines. Never expose an underlying grant to them.
        let (state, timed) = if projection.time_ms.is_some() {
            (projection.state, projection.windows)
        } else {
            (projection.effective(), BTreeMap::new())
        };
        Self {
            version: 1,
            session: turn.owner.session.0,
            branch: turn.selection.branch_id.0,
            generation: turn.selection.generation,
            owner: turn.owner.actor.0,
            revision,
            label: state.label,
            carry: state.carry.unwrap_or_default(),
            permissions: state.permissions,
            timed,
        }
    }
}
