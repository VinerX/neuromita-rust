use neuromita_identity::{CharacterId, SessionId};

use crate::{EventDraft, EventKind};

#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LapRestRole {
    PlayerRests,
    MitaRests,
}

impl LapRestRole {
    pub const fn permission(self) -> &'static str {
        match self {
            Self::PlayerRests => "lap_player_rests",
            Self::MitaRests => "lap_mita_rests",
        }
    }

    pub fn for_permission(action: &str) -> Option<Self> {
        [Self::PlayerRests, Self::MitaRests]
            .into_iter()
            .find(|role| role.permission() == action)
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::PlayerRests => "The player wants to rest their head on your lap.",
            Self::MitaRests => "The player offers you their lap to rest your head on.",
        }
    }

    pub fn from_payload(action: &str, value: &serde_json::Value) -> Option<Self> {
        use serde::Deserialize;
        if !value.is_string() {
            return None;
        }
        let role = Self::deserialize(value).ok()?;
        (action == "lap_rest" || action == role.permission()).then_some(role)
    }
}

/// Canonical wire ID. Carry has its own field outside the permissions map.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlayerAction(&'static str);

impl PlayerAction {
    pub const PERMISSIONS: &[&str] = &[
        "hug",
        "patting",
        "kiss",
        "romance_hold",
        "lap_rest",
        LapRestRole::PlayerRests.permission(),
        LapRestRole::MitaRests.permission(),
        "hold_hands",
        "walk_hand_player",
        "walk_hand_mita",
        "walk_arm_player",
        "hand_chain",
        "follow_player",
        "meal",
        "give_item",
    ];

    pub fn parse(id: &str) -> Option<Self> {
        Self::PERMISSIONS
            .iter()
            .copied()
            .chain(["carry"])
            .find(|&action| action == id)
            .map(Self)
    }

    pub fn as_str(self) -> &'static str {
        self.0
    }
}

/// Evidence for one observer at the captured timeline prefix.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InteractionRequest {
    pub session_id: SessionId,
    pub sequence: u64,
    pub action: PlayerAction,
}

pub(crate) enum RequestMarker {
    Absent,
    Invalid,
    Valid(CharacterId, PlayerAction),
}

impl EventDraft {
    pub fn interaction_recipient(&self) -> Option<CharacterId> {
        match self.request_marker() {
            RequestMarker::Valid(recipient, _) => Some(recipient),
            _ => None,
        }
    }

    pub(crate) fn request_marker(&self) -> RequestMarker {
        if self.kind != EventKind::UnityEvent {
            return RequestMarker::Absent;
        }
        let Some(raw) = self.payload.get("relationship_ask") else {
            return RequestMarker::Absent;
        };
        let Some(action) = raw.as_str().and_then(PlayerAction::parse) else {
            return RequestMarker::Invalid;
        };
        match self.payload.get("lap_rest_role") {
            Some(value) if LapRestRole::from_payload(action.as_str(), value).is_none() => {
                return RequestMarker::Invalid;
            }
            None if LapRestRole::for_permission(action.as_str()).is_some() => {
                return RequestMarker::Invalid;
            }
            _ => {}
        }
        let Some(&recipient) = self.observers.first() else {
            return RequestMarker::Invalid;
        };
        if self.actor.is_some()
            || self.observers.len() != 1
            || recipient == CharacterId::GameMaster
            || recipient.runtime_profile().visual_novel
        {
            return RequestMarker::Invalid;
        }
        RequestMarker::Valid(recipient, action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BranchId, TimelineFact, view::MitaView};
    use neuromita_identity::CharacterId::{Crazy, GameMaster, Kind, TwoD};
    use serde_json::json;

    fn ask() -> EventDraft {
        let mut draft = EventDraft::new(EventKind::UnityEvent);
        draft.observers.insert(Kind);
        draft
            .payload
            .insert("relationship_ask".into(), json!("patting"));
        draft
    }

    #[test]
    fn lap_permissions_are_directional_and_require_matching_evidence() {
        for (role, other) in [
            (LapRestRole::PlayerRests, LapRestRole::MitaRests),
            (LapRestRole::MitaRests, LapRestRole::PlayerRests),
        ] {
            let mut draft = ask();
            let key = role.permission();
            draft.payload.insert("relationship_ask".into(), json!(key));
            assert_eq!(draft.interaction_recipient(), None);
            draft.payload.insert("lap_rest_role".into(), json!(other));
            assert_eq!(draft.interaction_recipient(), None);
            draft.payload.insert("lap_rest_role".into(), json!(role));
            assert_eq!(draft.interaction_recipient(), Some(Kind));
            assert_ne!(
                PlayerAction::parse(key),
                PlayerAction::parse(other.permission())
            );
            assert_eq!(
                LapRestRole::from_payload("lap_rest", &json!(role)),
                Some(role)
            );
        }
    }

    #[test]
    fn only_a_canonical_action_from_the_player_to_one_eligible_recipient_counts() {
        let mut draft = ask();
        for action in PlayerAction::PERMISSIONS.iter().copied().chain(["carry"]) {
            if let Some(role) = LapRestRole::for_permission(action) {
                draft.payload.insert("lap_rest_role".into(), json!(role));
            } else {
                draft.payload.remove("lap_rest_role");
            }
            draft
                .payload
                .insert("relationship_ask".into(), json!(action));
            assert_eq!(draft.interaction_recipient(), Some(Kind));
            assert_eq!(PlayerAction::parse(action).unwrap().as_str(), action);
        }
        for invalid in [
            json!("Patting"),
            json!(" patting"),
            json!("cards"),
            json!(1),
            json!(null),
        ] {
            draft.payload.insert("relationship_ask".into(), invalid);
            assert_eq!(draft.interaction_recipient(), None);
        }
        let mut draft = ask();
        draft.payload.clear();
        draft
            .payload
            .insert("text".into(), json!("relationship_ask: patting"));
        assert_eq!(draft.interaction_recipient(), None);
        let mut draft = ask();
        draft.actor = Some("Player".into());
        assert_eq!(draft.interaction_recipient(), None);
        draft.actor = None;
        draft.kind = EventKind::PlayerMessage;
        assert_eq!(draft.interaction_recipient(), None);
        draft.kind = EventKind::UnityEvent;
        for observers in [vec![], vec![Kind, Crazy], vec![GameMaster], vec![TwoD]] {
            draft.observers = observers.into_iter().collect();
            assert_eq!(draft.interaction_recipient(), None);
        }
    }

    #[test]
    fn a_reveal_does_not_transfer_a_private_request_or_its_text() {
        let session_id = SessionId::new();
        let branch = BranchId::new();
        let fact = |sequence, draft| TimelineFact {
            session_id,
            branch_id: branch,
            sequence,
            draft,
        };
        let request = ask();
        let id = request.id;
        let mut reveal = EventDraft::new(EventKind::CharacterKnowledgeRevealed);
        reveal.observers.insert(Crazy);
        reveal.payload.insert("event_ids".into(), json!([id.0]));
        let mut reset = EventDraft::new(EventKind::CharacterContextReset);
        reset.observers.insert(Kind);
        let facts = [fact(1, request), fact(2, reveal), fact(3, reset)];
        let view = |at, who| MitaView::from_facts(branch, at, who, &facts);
        assert!(view(0, Kind).interaction_request(id).is_none());
        let visible = view(1, Kind);
        let received = visible.interaction_request(id).unwrap();
        assert_eq!(received.session_id, session_id);
        assert_eq!(received.sequence, 1);
        assert_eq!(received.action.as_str(), "patting");
        assert_eq!(visible.world_events().len(), 1);
        assert!(crate::knows(&facts, Crazy, id));
        let other = view(2, Crazy);
        assert!(other.interaction_request(id).is_none());
        assert!(other.world_events().is_empty());
        assert!(other.context_entries().is_empty());
        assert!(view(3, Kind).interaction_request(id).is_none());
    }
}
