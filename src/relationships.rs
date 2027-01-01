//! A private, directed relationship belongs to the accepted reply and its cause.
use crate::{
    identity::{BranchId, CharacterId, EventId},
    memory::{CharacterMemories, MemoryId, MemoryIsland, MemoryKind},
};
use neuromita_timeline::ActorKey;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};
use uuid::Uuid;

pub(crate) const PAIR_GAMES: &[&str] = &["cards", "hammer", "tv.fight", "tv.pinguin"];

pub(crate) fn player_action(id: &str) -> bool {
    neuromita_timeline::PlayerAction::parse(id).is_some()
}

const ACTIONS: &[&str] = neuromita_timeline::PlayerAction::PERMISSIONS;

pub(crate) const CAPABILITY: &str = "relationships.player.v1";
const LABEL_LIMIT: usize = 40;
pub(crate) const PUBLIC_LABEL_RULE: &str = "Until you name the player's role, the HUD shows Stranger (Незнакомец). This default says nothing about your memories. Reconsider state_update.relationships.player.label when asked who the player is to you, at a first clear impression or a lasting change in trust or role. If missing or outdated, write a short public name matching your reply in the dialogue language (max 40 characters). Otherwise omit it. Never repeat the default, mood, score, private reasons or permissions.";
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
    pub(crate) social: SocialInput,
    pub(crate) life: Option<crate::identity::HardcoreTurnScope>,
    peers: Vec<PeerState>,
}

impl PlayerProjection {
    fn apply_peer(&mut self, change: &PeerState) {
        if let Some(state) = self.peers.iter_mut().find(|p| p.target == change.target) {
            if let Some(label) = &change.label {
                state.label = Some(label.clone());
            }
            if change.hand_chain.is_some() {
                state.hand_chain = change.hand_chain;
            }
            state.games.extend(change.games.clone());
            if change.invite_game.is_some() {
                state.invite_game.clone_from(&change.invite_game);
            }
            if change.invite_walk.is_some() {
                state.invite_walk = change.invite_walk;
            }
        } else {
            self.peers.push(change.clone());
        }
    }

    fn validate_turn(&self, update: &RelationshipUpdate) -> Result<(), &'static str> {
        if !update.valid() {
            return Err("invalid relationship patch");
        }
        if let Some(role) = self
            .social
            .ask
            .as_deref()
            .and_then(LapRestRole::for_permission)
        {
            let wrong_lap = |key: &str| {
                key == "lap_rest" || LapRestRole::for_permission(key).is_some_and(|r| r != role)
            };
            if update.player.decisions().any(|(key, value)| {
                wrong_lap(key) && matches!(value, Permission::Allow | Permission::Once)
            }) || update
                .player
                .temporary
                .iter()
                .any(|(key, rule)| wrong_lap(key) && rule.decision == Permission::Allow)
            {
                return Err("cannot grant another lap role in this reply");
            }
        }
        if !update.player.temporary.is_empty() && self.time_ms.is_none() {
            return Err("temporary relationship update requires a game clock");
        }
        if update
            .peer
            .as_ref()
            .is_some_and(|peer| self.resolve_peer(peer).is_none())
        {
            return Err("relationship peer outside current participant list");
        }
        Ok(())
    }

    pub(crate) fn permits(&self, update: &RelationshipUpdate) -> bool {
        self.validate_turn(update).is_ok()
            && (!self.social.controlled
                || (update.peer.is_none()
                    && update.player.label.is_none()
                    && update.player.summary.is_none()
                    && update
                        .player
                        .decisions()
                        .all(|(_, d)| matches!(d, Permission::Deny | Permission::Ask))
                    && update
                        .player
                        .temporary
                        .values()
                        .all(|r| r.decision != Permission::Allow)))
    }

    pub(crate) fn restricted_update(
        &self,
        update: &RelationshipUpdate,
    ) -> Result<Option<RelationshipUpdate>, &'static str> {
        self.validate_turn(update)?;
        if !self.social.controlled {
            return Err("relationship filtering requires mind control");
        }
        let mut safe = RelationshipUpdate::default();
        for (key, decision) in update.player.decisions() {
            if matches!(decision, Permission::Deny | Permission::Ask) {
                safe.player.set(key, decision);
            }
        }
        for (key, rule) in &update.player.temporary {
            if matches!(rule.decision, Permission::Deny | Permission::Ask) {
                safe.player.temporary.insert(key.clone(), rule.clone());
            }
        }
        Ok(self.permits(&safe).then_some(safe))
    }

    fn resolve_peer(&self, peer: &PeerPatch) -> Option<PeerState> {
        let target = self
            .social
            .nearby
            .get(usize::from(peer.target.checked_sub(1)?))?
            .clone();
        Some(PeerState {
            target,
            label: peer.label.clone(),
            hand_chain: peer.hand_chain,
            invite_walk: peer.invite_walk,
            games: peer.games.clone(),
            invite_game: peer.invite_game.clone(),
        })
    }

    pub(crate) fn consent_instruction(&self) -> Option<String> {
        let action = self.social.ask.as_deref()?;
        if self.social.controlled {
            return None;
        }
        let field = if action == "carry" {
            action.to_owned()
        } else {
            format!("permissions.{action}")
        };
        Some(format!(
            "For this request, match your words to state_update.relationships.player.{field}: use \"once\" if agreeing this time only, \"allow\" for ongoing permission, \"deny\" to refuse, \"ask\" to ask again. Speech alone cannot grant permission. A timed ask is not consent."
        ))
    }

    pub(crate) fn social_prompt(&self) -> Option<String> {
        let mut parts = Vec::new();
        if self.social.controlled {
            parts.push("Under mind control. Forced acts are not consent or closeness. Only deny/ask may change.".to_owned());
        }
        if let Some(action) = &self.social.ask {
            parts.push(format!(
                "Consent requested for {action}. Answer explicitly. Do not start it."
            ));
        }
        if let Some(mood) = &self.social.mood {
            parts.push(format!("Current feeling: {mood}. Temporary only."));
        }
        if !self.social.controlled && !self.social.nearby.is_empty() {
            parts.push("state_update.relationships.peer: target (slot), label, hand_chain or games[id] (allow/deny/ask), invite_walk, invite_game (cards/hammer/tv.fight/tv.pinguin/none).".into());
            for (i, target) in self.social.nearby.iter().enumerate() {
                let state = self.peers.iter().find(|p| &p.target == target);
                let label = state.and_then(|s| s.label.as_deref()).unwrap_or("");
                let hand = state.and_then(|s| s.hand_chain).unwrap_or_default();
                let invite = state.and_then(|s| s.invite_walk).unwrap_or(false);
                let mut play = String::new();
                if let Some(state) = state {
                    for (id, permission) in &state.games {
                        play.push_str(&format!(" {id}={permission:?}"));
                    }
                    if let Some(id) = &state.invite_game {
                        play.push_str(&format!(" invite_game={id}"));
                    }
                }
                parts.push(format!(
                    "{} {} [{}] {label:?} {hand:?} invite={invite}{play}",
                    i + 1,
                    target.character,
                    target.actor_id
                ));
            }
        }
        (!parts.is_empty()).then(|| parts.join(" "))
    }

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
        (!remaining.is_empty()).then(|| format!("[Remaining] {}", remaining.join(" ")))
    }

    pub(crate) fn fit_participants(&mut self) {
        while !self.social.nearby.is_empty() && self.prompt().chars().count() > 800 {
            self.social.nearby.pop();
        }
    }

    pub(crate) fn prompt(&self) -> String {
        if self.social.controlled {
            let social = self.social_prompt().expect("controlled turn has guidance");
            let timed = if self.time_ms.is_some() {
                " Or temporary.<action>={decision:deny/ask,seconds:1..65535} instead."
            } else {
                ""
            };
            return format!(
                "[Persistent State] {social} Omit state_update unless explicitly refusing or asking. Only state_update.relationships.player.carry or permissions.<action> may change (deny/ask).{timed} Actions: {}.",
                ACTIONS.join(",")
            );
        }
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
        let mut state = self.effective();
        let instructions = if let Some(social) = self.social_prompt() {
            format!(
                "[Persistent State] {initial} {social} Optional state_update.relationships.player: label, summary, carry, permissions. allow/deny/ask/once.{timed} Data: "
            )
        } else {
            let missing = ACTIONS
                .iter()
                .copied()
                .filter(|key| !state.permissions.contains_key(*key))
                .collect::<Vec<_>>();
            let keys = if missing.is_empty() {
                "keys below".to_owned()
            } else if state.permissions.is_empty() {
                missing.join(",")
            } else {
                format!("keys below plus {}", missing.join(","))
            };
            format!(
                "[Persistent State] {initial} Optional state_update.relationships.player: label (public,{LABEL_LIMIT}), summary (private,{SUMMARY_LIMIT}), carry (pickup), permissions ({keys}). allow/deny/ask/once (single use).{timed} Scores/coercion never grant consent. Current data: "
            )
        };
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

#[test]
fn lap_reply_cannot_authorize_the_reverse_or_legacy_action() {
    for role in [LapRestRole::PlayerRests, LapRestRole::MitaRests] {
        let mut projection = PlayerProjection {
            time_ms: Some(1),
            ..Default::default()
        };
        projection.social.ask = Some(role.permission().into());
        projection.social.lap_role = Some(role);
        for key in ["lap_rest", "lap_mita_rests", "lap_player_rests"] {
            for patch in [
                json!({"permissions":{(key):"once"}}),
                json!({"permissions":{(key):"allow"}}),
                json!({"temporary":{(key):{"decision":"allow","seconds":60}}}),
            ] {
                let change = serde_json::from_value(json!({"player":patch})).unwrap();
                assert_eq!(projection.permits(&change), key == role.permission());
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateUpdate {
    pub relationships: RelationshipUpdate,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Peer {
    pub(crate) actor_id: String,
    pub(crate) character: CharacterId,
    pub(crate) epoch: Option<u64>,
}

impl Peer {
    pub(crate) fn valid(&self) -> bool {
        self.character != CharacterId::GameMaster
            && !self.actor_id.trim().is_empty()
            && self.actor_id.len() <= 128
            && !self.actor_id.contains(['<', '>', '[', ']'])
            && !self.actor_id.chars().any(char::is_control)
    }
}

pub(crate) use neuromita_timeline::LapRestRole;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SocialInput {
    pub(crate) nearby: Vec<Peer>,
    pub(crate) controlled: bool,
    pub(crate) ask: Option<String>,
    #[serde(skip)]
    pub(crate) lap_role: Option<LapRestRole>,
    mood: Option<String>,
}

impl SocialInput {
    pub(crate) fn validate(
        &self,
        owner: CharacterId,
        scope: Option<&crate::identity::HardcoreTurnScope>,
    ) -> bool {
        self.nearby.len() <= 4
            && self.nearby.iter().enumerate().all(|(i, p)| {
                p.valid()
                    && self.nearby[..i]
                        .iter()
                        .all(|other| other.actor_id != p.actor_id)
                    && match scope {
                        Some(s) => p.epoch.is_some() && p.actor_id != s.actor_instance_id,
                        None => p.epoch.is_none() && p.character != owner,
                    }
            })
            && self.ask.as_deref().is_none_or(player_action)
            && match self.ask.as_deref() {
                Some("lap_rest") => true,
                ask => self.lap_role == ask.and_then(LapRestRole::for_permission),
            }
            && self.mood.as_deref().is_none_or(|m| {
                matches!(
                    m,
                    "bored" | "restless" | "afraid of player" | "afraid of threat" | "engaged"
                )
            })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerPatch {
    target: u8,
    label: Option<String>,
    hand_chain: Option<Permission>,
    invite_walk: Option<bool>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    games: BTreeMap<String, Permission>,
    #[serde(skip_serializing_if = "Option::is_none")]
    invite_game: Option<String>,
}

fn valid_peer_change(
    label: &Option<String>,
    hand: Option<Permission>,
    invite: Option<bool>,
    games: &BTreeMap<String, Permission>,
    invite_game: Option<&str>,
) -> bool {
    (label.is_some()
        || hand.is_some()
        || invite.is_some()
        || !games.is_empty()
        || invite_game.is_some())
        && games.iter().all(|(id, decision)| {
            PAIR_GAMES.contains(&id.as_str()) && *decision != Permission::Once
        })
        && invite_game.is_none_or(|id| id == "none" || PAIR_GAMES.contains(&id))
        && hand != Some(Permission::Once)
        && label.as_ref().is_none_or(|l| {
            PlayerPatch {
                label: Some(l.clone()),
                ..Default::default()
            }
            .valid()
        })
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PeerState {
    target: Peer,
    label: Option<String>,
    hand_chain: Option<Permission>,
    invite_walk: Option<bool>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    games: BTreeMap<String, Permission>,
    #[serde(skip_serializing_if = "Option::is_none")]
    invite_game: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelationshipUpdate {
    #[serde(default)]
    pub player: PlayerPatch,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peer: Option<PeerPatch>,
}

impl RelationshipUpdate {
    pub(crate) fn valid(&self) -> bool {
        (self.player.valid() || self.peer.is_some() && self.player == PlayerPatch::default())
            && self.peer.as_ref().is_none_or(|p| {
                (1..=4).contains(&p.target)
                    && valid_peer_change(
                        &p.label,
                        p.hand_chain,
                        p.invite_walk,
                        &p.games,
                        p.invite_game.as_deref(),
                    )
            })
    }
}

pub(crate) fn turn_schema(timed: bool, peer_count: usize) -> Value {
    let mut result = schema(timed);
    if peer_count > 0 {
        let rel = &mut result["properties"]["relationships"];
        rel.as_object_mut().unwrap().remove("required");
        let games: serde_json::Map<String, Value> = PAIR_GAMES
            .iter()
            .map(|id| {
                (
                    id.to_string(),
                    json!({"type":"string","enum":["allow","deny","ask"]}),
                )
            })
            .collect();
        let invites: Vec<_> = PAIR_GAMES.iter().copied().chain(["none"]).collect();
        rel["properties"]["peer"] = json!({"type":"object","required":["target"],"properties":{
            "target":{"type":"integer","minimum":1,"maximum":peer_count},
            "label":{"type":"string","maxLength":LABEL_LIMIT},
            "hand_chain":{"type":"string","enum":["allow","deny","ask"]},
            "invite_walk":{"type":"boolean"},
            "games":{"type":"object","properties":games,"additionalProperties":false},
            "invite_game":{"type":"string","enum":invites}
        }});
    }
    result
}

pub(crate) fn schema(timed: bool) -> Value {
    player_schema(timed, false)
}

impl PlayerProjection {
    pub(crate) fn response_schema(&self) -> Value {
        let timed = self.time_ms.is_some();
        if self.social.controlled {
            player_schema(timed, true)
        } else {
            turn_schema(timed, self.social.nearby.len())
        }
    }
}

fn player_schema(timed: bool, controlled: bool) -> Value {
    let decision = if controlled {
        json!({"type":"string","enum":["deny","ask"]})
    } else {
        json!({"type":"string","enum":["allow","deny","ask","once"]})
    };
    let actions: serde_json::Map<String, Value> = ACTIONS
        .iter()
        .map(|&name| (name.to_owned(), decision.clone()))
        .collect();
    let object = |properties: Value| {
        let mut schema = json!({"type":"object","properties":properties});
        if controlled {
            schema["additionalProperties"] = json!(false);
        }
        schema
    };
    let mut fields = if controlled {
        json!({})
    } else {
        json!({
            "label":{"type":"string","maxLength":LABEL_LIMIT,"description":"Public name for the player's role in your eyes. Set only on first meaningful definition or lasting change."},
            "summary":{"type":"string","maxLength":SUMMARY_LIMIT}
        })
    };
    fields["carry"] = decision.clone();
    fields["permissions"] = object(Value::Object(actions));
    if !controlled {
        fields["permissions"]["description"] = json!(
            "Set the requested action to once for one use, allow for ongoing consent, deny to refuse or ask to require another request. A timed ask grants nothing."
        );
    }
    if timed {
        let timed_choice = if controlled {
            decision
        } else {
            json!({"type":"string","enum":["allow","deny","ask"]})
        };
        let mut rule = object(json!({
            "decision":timed_choice,
            "seconds":{"type":"integer","minimum":1,"maximum":65535}
        }));
        rule["required"] = json!(["decision", "seconds"]);
        let keys = ACTIONS
            .iter()
            .copied()
            .chain(["carry"])
            .map(|name| (name.to_owned(), rule.clone()))
            .collect();
        fields["temporary"] = object(Value::Object(keys));
    }
    let mut relationships = object(json!({"player":object(fields)}));
    relationships["required"] = json!(["player"]);
    let mut state = object(json!({"relationships":relationships}));
    state["required"] = json!(["relationships"]);
    state
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelationshipChange {
    version: u8,
    pub(crate) owner: ActorKey,
    pub(crate) cause: EventId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source: Option<IslandSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    started_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    peer: Option<PeerState>,
    player: PlayerPatch,
}

impl RelationshipChange {
    pub(crate) fn player(
        owner: ActorKey,
        cause: EventId,
        update: RelationshipUpdate,
        projection: &PlayerProjection,
    ) -> Self {
        Self {
            version: 1,
            owner,
            cause,
            source: projection.initial_source,
            started_ms: projection
                .time_ms
                .filter(|_| !update.player.temporary.is_empty()),
            peer: update
                .peer
                .as_ref()
                .and_then(|p| projection.resolve_peer(p)),
            player: update.player,
        }
    }

    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        if self.version != 1
            || self.started_ms.is_some() == self.player.temporary.is_empty()
            || self
                .started_ms
                .is_some_and(|ms| ms > i64::MAX as u64 - 1000 * u64::from(u16::MAX))
            || !(self.player.valid()
                || (self.source.is_some() || self.peer.is_some())
                    && self.player == PlayerPatch::default())
            || self.peer.as_ref().is_some_and(|p| {
                !p.target.valid()
                    || !valid_peer_change(
                        &p.label,
                        p.hand_chain,
                        p.invite_walk,
                        &p.games,
                        p.invite_game.as_deref(),
                    )
            })
        {
            return Err("invalid relationship change");
        }
        Ok(())
    }
}

impl PlayerProjection {
    pub(crate) fn from_changes(
        source: Option<IslandSource>,
        changes: impl IntoIterator<Item = (EventId, RelationshipChange)>,
    ) -> Self {
        let mut projection = Self::default();
        let mut initialized = false;
        for (grant, change) in changes {
            if let Some(peer) = &change.peer {
                projection.apply_peer(peer);
            }
            if change.source.is_some() && change.source != source {
                continue;
            }
            initialized |= change.source.is_some() || change.player != PlayerPatch::default();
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
        projection
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(transparent)]
pub struct PlayerAccess {
    data: Arc<PlayerAccessData>,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename = "PlayerAccess")]
struct PlayerAccessData {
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
    #[serde(skip_serializing_if = "Option::is_none")]
    hardcore_actor_memory: Option<crate::identity::HardcoreTurnScope>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    peers: Vec<PeerAccess>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct PeerAccess {
    target: Peer,
    hand_chain: Permission,
    invite_walk: bool,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    games: BTreeMap<String, Permission>,
    #[serde(skip_serializing_if = "Option::is_none")]
    invite_game: Option<String>,
}

impl PlayerAccess {
    pub(crate) fn unity_receipt(&self, stamp: &Value) -> Option<Value> {
        let Some(scope) = &self.data.hardcore_actor_memory else {
            return stamp.is_null().then(|| json!(self));
        };
        let requested = crate::identity::HardcoreTurnScope::deserialize(stamp).ok()?;
        if &requested != scope
            || scope.session_id.0 != self.data.session
            || scope.branch_id.0 != self.data.branch
            || !stamp["character_id"].is_string()
        {
            return None;
        }

        // Unity compares the two UUID strings literally against its current actor lease.
        let mut receipt = json!(self);
        for key in ["session_id", "branch_id"] {
            let id = stamp[key].as_str()?;
            if !matches!(
                id.len(),
                uuid::fmt::Simple::LENGTH | uuid::fmt::Hyphenated::LENGTH
            ) {
                return None;
            }
            receipt["hardcore_actor_memory"][key] = json!(id);
        }
        Some(receipt)
    }

    pub(crate) fn accepted(
        owner: ActorKey,
        branch: BranchId,
        generation: u64,
        revision: u64,
        mut projection: PlayerProjection,
        patch: Option<&RelationshipUpdate>,
    ) -> Self {
        if let Some(change) = patch.filter(|change| projection.permits(change)) {
            projection.apply(&change.player, projection.time_ms);
            if let Some(peer) = change
                .peer
                .as_ref()
                .and_then(|p| projection.resolve_peer(p))
            {
                projection.apply_peer(&peer);
            }
        }
        // Old clients cannot enforce deadlines. Never expose an underlying grant to them.
        let (state, timed) = if projection.time_ms.is_some() {
            (projection.state, projection.windows)
        } else {
            (projection.effective(), BTreeMap::new())
        };
        let data = PlayerAccessData {
            version: 1,
            session: owner.session.0,
            branch: branch.0,
            generation,
            owner: owner.actor.0,
            revision,
            label: state.label,
            carry: state.carry.unwrap_or_default(),
            permissions: state.permissions,
            timed,
            hardcore_actor_memory: projection.life,
            peers: projection
                .peers
                .into_iter()
                .map(|p| PeerAccess {
                    target: p.target,
                    hand_chain: p.hand_chain.unwrap_or_default(),
                    invite_walk: p.invite_walk.unwrap_or(false),
                    games: p.games,
                    invite_game: p.invite_game.filter(|id| id != "none"),
                })
                .collect(),
        };
        Self {
            data: Arc::new(data),
        }
    }
}
