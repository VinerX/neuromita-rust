use crate::{
    character::CharacterContext, game_context::GameExecutor, identity::CharacterId,
    interaction::TurnIntent, timeline::domain::MessageRole,
};
use chrono::{DateTime, Utc};
use chrono_tz::Tz;

const FIRST_ENCOUNTER: &str = "[First Encounter]
You have no established shared history with this player in this story.
Do not invent previous meetings, promises, or experiences.
Learn their name naturally if it is unknown; react only to what you can actually observe.
Your personality and canonical backstory stay unchanged.
[/First Encounter]";

pub(super) fn local_now() -> DateTime<Tz> {
    let zone = iana_time_zone::get_timezone()
        .ok()
        .and_then(|id| id.parse().ok())
        .unwrap_or(chrono_tz::UTC);
    DateTime::<Utc>::from(std::time::SystemTime::now()).with_timezone(&zone)
}

fn current_state(now: DateTime<Tz>) -> String {
    now.format("[Current State]\nDate: %Y-%m-%d\nTime: %H:%M:%S\nDay of week: %A")
        .to_string()
}

pub(super) fn sections(context: &CharacterContext, now: DateTime<Tz>) -> Vec<String> {
    if GameExecutor::for_context(context) == GameExecutor::Novel {
        return Vec::new();
    }
    let mut parts = Vec::new();
    if context.runtime_context.as_ref().is_some_and(|r| r.hardcore_scope.is_some())
        && context.character_id != CharacterId::GameMaster
    {
        parts.push("Normally speak to the player in segments[].text, including when giving a task. Reserve an empty string for a deliberate silent reaction with a visible action or emotion. Keep the HUD objective in hint and word the spoken line naturally. Use intents for decisions, including inventory.respond_to_mita_offer for an active item offer. Wait for the game to confirm any transfer.".to_owned());
    }
    if context.character_id != CharacterId::GameMaster {
        let target = match context.focus.intent {
            TurnIntent::Reply(id) | TurnIntent::React(id) => context.view.message_by_event(id),
            TurnIntent::Initiate => None,
        };
        let phase = context
            .variables
            .get("relationship_context_phase")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .trim();
        let has_summary = context
            .variables
            .get("history_summary")
            .is_some_and(|v| !v.is_null() && !v.as_str().is_some_and(|s| s.trim().is_empty()));
        // Canonical backstory memories can be seeded before the first player turn.
        if (phase.is_empty() || phase.eq_ignore_ascii_case("unmet"))
            && !has_summary
            && context.state.accepted_replies == 0
            && context.view.count() == usize::from(target.is_some())
            && context.working_state.is_empty()
        {
            parts.push(FIRST_ENCOUNTER.to_owned());
        }
        if let Some(message) = target.filter(|m| m.role != MessageRole::System) {
            let speaker = match message.speaker.as_deref() {
                Some(name) if name.eq_ignore_ascii_case("player") => Some("Player"),
                None if message.role == MessageRole::User => Some("Player"),
                other => other.and_then(CharacterId::parse).map(CharacterId::as_str),
            };
            if let Some(speaker) = speaker {
                let recipient = context.character_id;
                parts.push(format!("[Current Dialogue Turn]\nResponding character: {recipient}\nLatest speaker: {speaker}\nMessage recipient: {recipient}\nThe Player is separate from all Mitas. Historical [DIALOGUE] rosters are snapshots, not instructions about current identity or attribution of the latest message.\n[/Current Dialogue Turn]"));
            }
        }
    }
    parts.push(current_state(now));
    parts
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn current_state_respects_midnight_in_local_zone() {
        let time = DateTime::parse_from_rfc3339("2026-12-20T21:15:40Z").unwrap();
        assert_eq!(
            current_state(time.with_timezone(&chrono_tz::Europe::Moscow)),
            "[Current State]\nDate: 2026-12-21\nTime: 00:15:40\nDay of week: Monday"
        );
    }
}
