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
pub struct PlayerPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub carry: Option<Permission>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub permissions: BTreeMap<String, Permission>,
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
            && self
                .label
                .as_deref()
                .is_none_or(|s| bounded(s, LABEL_LIMIT) && !s.contains(['<', '>']))
            && self
                .summary
                .as_deref()
                .is_none_or(|s| bounded(s, SUMMARY_LIMIT))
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

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PlayerProjection {
    pub(crate) state: PlayerPatch,
    pub(crate) initial_source: Option<IslandSource>,
    pub(crate) grants: BTreeMap<String, EventId>,
}

impl PlayerProjection {
    pub(crate) fn prompt(&self) -> String {
        let initial = if self.initial_source.is_some() {
            "First import: use only player facts from the relationship island. Never infer consent. "
        } else {
            "Omit on neutral turns. Only change what this exchange warrants. "
        };
        let instructions = format!(
            "[Persistent State] {initial}Optional state_update.relationships.player: label (public, {LABEL_LIMIT}), summary (private, {SUMMARY_LIMIT}), carry (pickup), permissions ({}). Use allow/deny/ask or once (single use) per action. Scores/coercion never grant consent. Data only: ",
            ACTIONS.join(",")
        );
        let mut state = self.state.clone();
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

pub(crate) fn schema() -> Value {
    let decision = json!({"type":"string","enum":["allow","deny","ask","once"]});
    let actions: serde_json::Map<String, Value> = ACTIONS
        .iter()
        .map(|&name| (name.to_owned(), decision.clone()))
        .collect();
    json!({"type":"object","required":["relationships"],"properties":{
        "relationships":{"type":"object","required":["player"],"properties":{
            "player":{"type":"object","properties":{
                "label":{"type":"string","maxLength":LABEL_LIMIT},
                "summary":{"type":"string","maxLength":SUMMARY_LIMIT},
                "carry":decision,
                "permissions":{"type":"object","properties":actions}
            }}
        }}
    }})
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
    player: PlayerPatch,
}

impl RelationshipChange {
    pub(crate) fn player(
        owner: ActorKey,
        cause: EventId,
        player: PlayerPatch,
        source: Option<IslandSource>,
    ) -> Self {
        Self {
            version: 1,
            owner,
            cause,
            source,
            player,
        }
    }

    pub(crate) fn validate(&self) -> Result<(), TimelineError> {
        if self.version != 1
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
            grants: BTreeMap::new(),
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
    let mut state = PlayerPatch::default();
    let mut initialized = false;
    let mut grants = BTreeMap::new();
    for (_, grant, change) in changes {
        if change.source.is_some() && change.source != source {
            continue;
        }
        initialized = true;
        let actions = change
            .player
            .permissions
            .iter()
            .map(|(key, value)| (key.as_str(), *value))
            .chain(change.player.carry.map(|value| ("carry", value)));
        for (key, value) in actions {
            if value == Permission::Once {
                grants.insert(key.to_owned(), grant);
            } else {
                grants.remove(key);
            }
        }
        state.apply(&change.player);
    }
    Ok(PlayerProjection {
        state,
        initial_source: source.filter(|_| !initialized),
        grants,
    })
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
}

impl PlayerAccess {
    pub(crate) fn accepted(
        turn: TimelineTurn,
        revision: u64,
        mut state: PlayerPatch,
        patch: Option<&PlayerPatch>,
    ) -> Self {
        if let Some(change) = patch {
            state.apply(change);
        }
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
        }
    }
}
