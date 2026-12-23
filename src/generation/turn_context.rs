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

fn duration(seconds: u64, history: bool) -> String {
    let (value, unit) = match seconds {
        0..60 => (seconds, "second"),
        60..3600 => (seconds / 60, "minute"),
        3600..86400 => (seconds / 3600, "hour"),
        _ if history || seconds < 365 * 86400 => (seconds / 86400, "day"),
        _ => (seconds / (365 * 86400), "year"),
    };
    format!("{value} {unit}{}", if value == 1 { "" } else { "s" })
}

#[derive(Default)]
pub(super) struct HistoryClock {
    previous_ms: Option<u64>,
    pub last_ms: Option<u64>,
}

impl HistoryClock {
    pub fn observe(
        &mut self,
        policy: crate::settings::DialogueTiming,
        at: u64,
        focus: bool,
        marker_allowed: bool,
        text: &mut String,
    ) {
        if at == 0
            || i64::try_from(at)
                .ok()
                .and_then(DateTime::<Utc>::from_timestamp_millis)
                .is_none()
        {
            return;
        }
        let previous = self.previous_ms.replace(at);
        if focus {
            return;
        }
        if policy.current_gap {
            self.last_ms = Some(at);
        }
        if policy.history_markers
            && policy.minimum_minutes != 0
            && marker_allowed
            && let Some(previous) = previous
        {
            let seconds = at.saturating_sub(previous) / 1000;
            if seconds >= 3600 && seconds >= u64::from(policy.minimum_minutes) * 60 {
                text.insert_str(0, &format!("[Gap: {}] ", duration(seconds, true)));
            }
        }
    }
}

fn append_gap(state: &mut String, now_ms: u64, last_ms: Option<u64>, player_reply: bool) {
    let Some(last) = last_ms else { return };
    let seconds = now_ms.saturating_sub(last) / 1000;
    state.push_str(&format!(
        "\nTime since last message: {}",
        duration(seconds, false)
    ));
    if !player_reply || seconds < 1800 {
        return;
    }
    let guidance = match seconds {
        ..21600 => "this was a noticeable pause. Briefly acknowledge it only if natural.",
        21600..86400 => {
            "this was a long absence. Normally acknowledge the Player's return, even after a short message."
        }
        86400..2592000 => {
            "this was a significant absence. Acknowledge the Player's return and react in character."
        }
        _ => {
            "this was an exceptionally long absence. Make the Player's return a clear part of your reaction."
        }
    };
    state.push_str(&format!("\nReturn behavior: {guidance} Use this time interval as context. Consider your personality, relationship and earlier conversation. If the Player explained they would be away, do not accuse them of leaving without warning."));
}

pub(super) fn sections(
    context: &CharacterContext,
    now: DateTime<Tz>,
    last_ms: Option<u64>,
) -> Vec<String> {
    if GameExecutor::for_context(context) == GameExecutor::Novel {
        return Vec::new();
    }
    let mut parts = Vec::new();
    let mut player_reply = false;
    let hardcore = context
        .runtime_context
        .as_ref()
        .and_then(|r| r.hardcore_scope.as_ref());
    if hardcore.is_some() && context.character_id != CharacterId::GameMaster {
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
            // Reply revisions survive death. The full view below is scoped to the current
            // life and is independent of the provider's shortened history window.
            && (context.state.accepted_replies == 0 || hardcore.is_some_and(|scope| scope.epoch > 0))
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
                player_reply = speaker == "Player"
                    && matches!(context.focus.intent, TurnIntent::Reply(_))
                    && !message.content.trim().is_empty();
                let recipient = context.character_id;
                parts.push(format!("[Current Dialogue Turn]\nResponding character: {recipient}\nLatest speaker: {speaker}\nMessage recipient: {recipient}\nThe Player is separate from all Mitas. Historical [DIALOGUE] rosters are snapshots, not instructions about current identity or attribution of the latest message.\n[/Current Dialogue Turn]"));
            }
        }
    }
    let mut state = current_state(now);
    append_gap(
        &mut state,
        now.timestamp_millis().max(0) as u64,
        last_ms,
        player_reply,
    );
    parts.push(state);
    parts
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn interaction_gap_matches_python_boundaries_and_only_guides_player_replies() {
        for (seconds, label, reaction) in [
            (1, "1 second", ""),
            (1799, "29 minutes", ""),
            (1800, "30 minutes", "noticeable pause"),
            (21600, "6 hours", "long absence"),
            (86400, "1 day", "significant absence"),
            (2592000, "30 days", "exceptionally long absence"),
            (31536000, "1 year", "exceptionally long absence"),
        ] {
            for player in [false, true] {
                let mut signal = String::new();
                append_gap(&mut signal, 5000 + seconds * 1000, Some(5000), player);
                assert!(signal.starts_with(&format!("\nTime since last message: {label}")));
                assert_eq!(
                    signal.contains("Return behavior:"),
                    player && !reaction.is_empty()
                );
                if player {
                    assert!(signal.contains(reaction));
                }
            }
        }
        let mut signal = String::new();
        append_gap(&mut signal, 1000, None, true);
        assert!(signal.is_empty());
        append_gap(&mut signal, 1000, Some(2000), true);
        assert_eq!(signal, "\nTime since last message: 0 seconds");
    }

    #[test]
    fn history_clock_skips_bad_timestamps_and_obeys_both_switches() {
        let mut clock = HistoryClock::default();
        let mut policy = crate::settings::DialogueTiming::default();
        let mut text = String::from("hello");
        clock.observe(policy, 1, false, false, &mut text);
        clock.observe(policy, 0, false, true, &mut text);
        clock.observe(policy, u64::MAX, false, true, &mut text);
        assert_eq!(clock.last_ms, Some(1));
        policy.minimum_minutes = 121;
        clock.observe(policy, 7200001, false, true, &mut text);
        policy.minimum_minutes = 0;
        clock.observe(policy, 14400001, false, true, &mut text);
        policy.minimum_minutes = 60;
        policy.history_markers = false;
        clock.observe(policy, 21600001, false, true, &mut text);
        assert_eq!(text, "hello");
        assert_eq!(clock.last_ms, Some(21600001));
        let mut clock = HistoryClock::default();
        policy.current_gap = false;
        policy.history_markers = true;
        clock.observe(policy, 1000, false, false, &mut text);
        clock.observe(policy, 86401000, false, true, &mut text);
        assert_eq!(text, "[Gap: 1 day] hello");
        assert_eq!(clock.last_ms, None);
    }

    #[test]
    fn current_state_respects_midnight_in_local_zone() {
        let time = DateTime::parse_from_rfc3339("2026-12-20T21:15:40Z").unwrap();
        assert_eq!(
            current_state(time.with_timezone(&chrono_tz::Europe::Moscow)),
            "[Current State]\nDate: 2026-12-21\nTime: 00:15:40\nDay of week: Monday"
        );
    }
}
