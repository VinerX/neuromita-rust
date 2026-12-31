mod history_query;

use std::{
    collections::{BTreeMap, HashMap},
    fmt::Write,
};

use serde_json::{Map, Value};

use crate::{
    character::CharacterContext,
    generation::PreparedPrompt,
    identity::{CharacterId, EventId, RequestId},
    interaction::TurnIntent,
    knowledge::history_window::HistoryWindow,
    timeline::{
        ContextAnchor,
        domain::MessageRole,
        view::{ContextEntry, MitaView},
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LlmRole {
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LlmMessage {
    pub role: LlmRole,
    pub text: String,
    pub source: Option<EventId>,
}

pub(crate) struct LlmConversation {
    pub source_observer: CharacterId,
    pub source_anchor: ContextAnchor,
    pub target: Option<EventId>,
    pub current_observation: Option<EventId>,
    pub system_instruction: String,
    pub messages: Vec<LlmMessage>,
}

pub(crate) fn message_text(fields: &Map<String, Value>) -> Option<String> {
    match fields.get("content")? {
        Value::String(text) => Some(text.clone()),
        Value::Array(parts) => {
            let texts: Vec<&str> = parts
                .iter()
                .filter_map(Value::as_object)
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .collect();
            Some(texts.join("\n"))
        }
        _ => None,
    }
}

fn identities(fields: &Map<String, Value>, key: &str) -> Vec<String> {
    fields
        .get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

fn speaker_prefix(
    listener: CharacterId,
    role: MessageRole,
    speaker: Option<&str>,
    fields: &Map<String, Value>,
) -> String {
    if role == MessageRole::User && speaker == Some("World") {
        return String::new();
    }
    let mut targets = identities(fields, "targets");
    if targets.is_empty()
        && let Some(target) = fields.get("target").and_then(Value::as_str)
        && !target.is_empty()
    {
        targets.push(target.to_owned());
    }
    let participants = identities(fields, "participants");
    let actor = speaker.unwrap_or(if role == MessageRole::User {
        "player"
    } else {
        ""
    });
    let other_participants: Vec<_> = participants
        .iter()
        .filter(|person| *person != actor && !targets.contains(person))
        .cloned()
        .collect();

    match role {
        MessageRole::User => {
            let needs_identity =
                actor != "player" || targets.iter().any(|target| target != &listener.to_string());
            if !needs_identity && other_participants.is_empty() {
                return String::new();
            }
            let mut metadata = format!("Собеседник: {actor}");
            if !targets.is_empty() {
                metadata.push_str(" -> ");
                metadata.push_str(&targets.join(", "));
            }
            if !other_participants.is_empty() {
                metadata.push_str("; другие участники: ");
                metadata.push_str(&other_participants.join(", "));
            }
            format!("[{metadata}] ")
        }
        MessageRole::Assistant => {
            let non_player: Vec<_> = targets
                .into_iter()
                .filter(|target| target != "player")
                .collect();
            if non_player.is_empty() && other_participants.is_empty() {
                return String::new();
            }
            let mut metadata = String::new();
            if !non_player.is_empty() {
                metadata.push_str("To: ");
                metadata.push_str(&non_player.join(", "));
            }
            if !other_participants.is_empty() {
                if !metadata.is_empty() {
                    metadata.push_str("; ");
                }
                metadata.push_str("другие участники: ");
                metadata.push_str(&other_participants.join(", "));
            }
            format!("[{metadata}] ")
        }
        MessageRole::System => String::new(),
    }
}

pub(crate) fn project_history(
    view: &MitaView,
    listener: CharacterId,
    target: Option<(EventId, TurnIntent)>,
) -> (Vec<LlmMessage>, bool) {
    project_history_window(view, listener, target, None, None)
}

pub(crate) fn project_history_window(
    view: &MitaView,
    listener: CharacterId,
    target: Option<(EventId, TurnIntent)>,
    window: Option<&HistoryWindow>,
    current_observation: Option<EventId>,
) -> (Vec<LlmMessage>, bool) {
    let policy = crate::settings::DialogueTiming {
        current_gap: false,
        history_markers: false,
        ..Default::default()
    };
    let (messages, target_index) = timed_history(
        view,
        listener,
        target,
        window,
        current_observation,
        policy,
        &mut Default::default(),
    );
    (messages, target_index.is_some())
}

fn timed_history(
    view: &MitaView,
    listener: CharacterId,
    target: Option<(EventId, TurnIntent)>,
    window: Option<&HistoryWindow>,
    current_observation: Option<EventId>,
    timing: crate::settings::DialogueTiming,
    clock: &mut super::turn_context::HistoryClock,
) -> (Vec<LlmMessage>, Option<usize>) {
    let context_entries = view.context_entries();
    let target_id = target.map(|(id, _)| id);
    let feedback = collect_action_feedback(&context_entries);
    let mut entries = context_entries
        .iter()
        .filter(|entry| {
            !matches!(entry, ContextEntry::Message(message)
            if message.unity_action_receipt().is_some() && Some(message.event_id) != target_id)
        })
        .collect::<Vec<_>>();
    if let Some(window) = window {
        entries.retain(|entry| {
            !matches!(entry, ContextEntry::World(event)
            if crate::knowledge::history_window::is_activity(event)
            && !window.is_active(event.event_id) && Some(event.event_id) != target_id)
        });
        // A Unity observation preceding an evicted reply must not outlive that
        // reply in the active dialogue. Use knowledge order, never wall time.
        let cutoff = entries.iter().rposition(|entry| {
            matches!(entry, ContextEntry::Message(m)
                if Some(m.event_id) != current_observation
                    && !window.is_active(m.event_id))
        });
        if let Some(cutoff) = cutoff {
            entries = entries
                .into_iter()
                .enumerate()
                .filter_map(|(index, entry)| {
                    let expired = index < cutoff
                        && matches!(entry, ContextEntry::World(event)
                        if event.kind == crate::timeline::domain::EventKind::UnityEvent
                            && Some(event.event_id) != target_id);
                    (!expired).then_some(entry)
                })
                .collect();
        }
    }
    let position = entries.iter().position(|entry| match entry {
        ContextEntry::Message(message) => Some(message.event_id) == target_id,
        ContextEntry::World(event) => Some(event.event_id) == target_id,
    });
    let focus_needs_marker = position.is_some_and(|index| {
        target.is_some_and(|(_, intent)| matches!(intent, TurnIntent::React(_)))
            || index + 1 < entries.len()
    });
    let mut messages = Vec::with_capacity(entries.len());
    let mut target_index = None;
    for entry in entries {
        if let (Some(window), ContextEntry::Message(message)) = (window, entry)
            && Some(message.event_id) != current_observation
            && !window.is_active(message.event_id)
        {
            continue;
        }
        let (id, role, mut text, source, has_media) = match entry {
            ContextEntry::Message(message) => {
                let Some(text) = message_text(&message.fields) else {
                    continue;
                };
                let role = if message.role == MessageRole::Assistant {
                    LlmRole::Assistant
                } else {
                    LlmRole::User
                };
                let mut text = if message.role == MessageRole::System {
                    format!("Сведения сессии:\n{text}")
                } else {
                    format!(
                        "{}{}",
                        speaker_prefix(
                            listener,
                            message.role,
                            message.speaker.as_deref(),
                            &message.fields
                        ),
                        text
                    )
                };
                if message.role == MessageRole::Assistant
                    && let Some(receipts) = message
                        .diagnostic_request()
                        .and_then(|id| feedback.get(&id))
                {
                    append_action_feedback(&mut text, receipts);
                }
                let has_media = message
                    .fields
                    .get("content")
                    .and_then(Value::as_array)
                    .is_some_and(|parts| {
                        parts.iter().any(|part| {
                            matches!(
                                part.get("type").and_then(Value::as_str),
                                Some("image" | "audio" | "file")
                            )
                        })
                    });
                (
                    message.event_id,
                    role,
                    text,
                    Some(message.event_id),
                    has_media,
                )
            }
            ContextEntry::World(event) => {
                let details =
                    if let Some(text) = crate::knowledge::history_retrieval::activity_text(event) {
                        text
                    } else if event.kind == crate::timeline::domain::EventKind::UnityEvent
                        && event.actor.is_none()
                        && event.payload.len() == 1
                        && let Some(text) = event.payload.get("text").and_then(Value::as_str)
                    {
                        crate::game_context::unity_prompt::neutralize(text)
                    } else {
                        serde_json::json!({
                            "kind": event.kind,
                            "actor": event.actor,
                            "occurred_at_unix_ms": event.occurred_at_unix_ms,
                            "data": event.payload,
                        })
                        .to_string()
                    };
                (
                    event.event_id,
                    LlmRole::User,
                    format!("[Event] {details}"),
                    None,
                    false,
                )
            }
        };
        if text.trim().is_empty() && !has_media {
            continue;
        }
        if Some(id) != current_observation {
            let (at, marker) = match entry {
                ContextEntry::Message(m) => (
                    m.occurred_at_unix_ms,
                    m.kind == crate::timeline::domain::EventKind::PlayerMessage,
                ),
                ContextEntry::World(e) => (e.occurred_at_unix_ms, true),
            };
            clock.observe(timing, at, Some(id) == target_id, marker, &mut text);
        }
        if Some(id) == target_id {
            target_index = Some(messages.len());
            if focus_needs_marker {
                let label = match target.map(|(_, intent)| intent) {
                    Some(TurnIntent::React(_)) => "Событие, вызвавшее текущую реакцию",
                    Some(TurnIntent::Reply(_)) => {
                        "Сообщение или событие, на которое готовится текущий ответ"
                    }
                    _ => "Сообщение, на которое готовится текущий ответ",
                };
                text = format!("{label}:\n{text}");
            }
        }
        messages.push(LlmMessage { role, text, source });
    }
    (messages, target_index)
}

#[derive(Clone, Copy)]
struct ActionResult<'a> {
    seq: u64,
    status: &'a str,
    detail: &'a str,
}

type TurnActionResults<'a> = BTreeMap<(u64, &'a str, u64), ActionResult<'a>>;

fn collect_action_feedback(entries: &[ContextEntry]) -> HashMap<RequestId, TurnActionResults<'_>> {
    let mut turns = HashMap::<_, TurnActionResults<'_>>::new();
    for entry in entries {
        let ContextEntry::Message(message) = entry else {
            continue;
        };
        let Some(receipt) = message.unity_action_receipt() else {
            continue;
        };
        let (Some(turn), Some(segment), Some(field), Some(index), Some(seq), Some(status)) = (
            receipt["turn_uid"]
                .as_str()
                .and_then(|id| uuid::Uuid::parse_str(id).ok()),
            receipt["segment"].as_u64(),
            receipt["field"].as_str(),
            receipt["index"].as_u64(),
            receipt["seq"].as_u64(),
            receipt["status"].as_str(),
        ) else {
            continue;
        };
        let slot = (segment, field, index);
        let results = turns.entry(RequestId(turn)).or_default();
        if results.get(&slot).is_none_or(|previous| previous.seq < seq) {
            results.insert(
                slot,
                ActionResult {
                    seq,
                    status,
                    detail: receipt["detail"].as_str().unwrap_or_default(),
                },
            );
        }
    }
    turns
}

fn append_action_feedback(text: &mut String, receipts: &TurnActionResults<'_>) {
    text.push_str("\n\n[UNITY ACTION RESULTS]\n");
    for (&(segment, field, index), result) in receipts {
        let _ = write!(
            text,
            "- Segment {}, {field}[{index}]: {}",
            segment.saturating_add(1),
            result.status
        );
        if matches!(
            result.status,
            "rejected" | "failed" | "cancelled" | "skipped"
        ) && !result.detail.trim().is_empty()
        {
            let detail = result
                .detail
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let _ = write!(text, " ({detail})");
        }
        text.push('\n');
    }
    text.push_str("[/UNITY ACTION RESULTS]");
}

fn uses_unity(context: &CharacterContext) -> bool {
    context
        .runtime_context
        .as_ref()
        .is_some_and(|runtime| runtime.executor != crate::game_context::GameExecutor::Native)
}

fn nonverbal_request(runtime: &crate::game_context::GameRuntimeContext) -> Option<&str> {
    if runtime.executor != crate::game_context::GameExecutor::Unity {
        return None;
    }
    let action = runtime.relationship_social.ask.as_deref()?;
    let rules = runtime
        .world
        .get("runtime_rules")
        .or_else(|| runtime.world.get("exact_gameplay_context"))?
        .as_str()?;
    let prefix = format!("[PlayerGesture:{action}] ");
    let mut matches = rules.lines().filter_map(|line| line.strip_prefix(&prefix));
    let message = matches.next()?;
    let intent = message
        .strip_prefix("Игрок без слов показывает, что хочет")?
        .strip_suffix(". Он ждёт твоей реакции.")?;
    (matches.next().is_none()
        && !intent.is_empty()
        && intent.len() <= 240
        && intent
            .chars()
            .all(|c| matches!(c, 'а'..='я' | 'ё' | ' ' | ',' | '-')))
    .then_some(message)
}

impl LlmConversation {
    /// Keep stable and dynamic segments separate until provider serialization.
    /// The legacy character prompt is used only when no prompt set is assigned.
    pub(crate) fn system_segments(
        &self,
        context: &CharacterContext,
        prepared: Option<&PreparedPrompt>,
    ) -> Vec<String> {
        let mut segments = match prepared {
            Some(prepared) => {
                let mut segments = Vec::with_capacity(prepared.stable.len() + 1);
                segments.push(context.description.to_string());
                segments.extend(prepared.stable.iter().map(|s| s.to_string()));
                segments
            }
            None => vec![self.system_instruction.clone()],
        };
        if let Some(runtime) = context.runtime_context.as_ref().filter(|runtime| {
            runtime.executor == crate::game_context::GameExecutor::Unity
                && runtime.hardcore_scope.is_none()
        }) {
            segments.extend(crate::game_context::unity_prompt::static_sections(runtime));
            segments.extend(
                crate::game_context::unity_prompt::turn_instruction_sections(
                    runtime,
                    context.character_id,
                ),
            );
        }
        if let Some(runtime) = context.runtime_context.as_ref().filter(|r| {
            r.executor == crate::game_context::GameExecutor::Unity && r.hardcore_scope.is_some()
        }) && let Some(instructions) =
            crate::game_context::unity_prompt::exact_sections(runtime, true)
        {
            segments.extend(instructions);
        }
        if context
            .runtime_context
            .as_ref()
            .is_some_and(|r| r.hardcore_scope.is_some())
            && context.character_id != CharacterId::GameMaster
            && !context.character_id.runtime_profile().visual_novel
        {
            segments.push("Normally speak to the player in segments[].text, including when giving a task. Reserve an empty string for a deliberate silent reaction with a visible action or emotion. Keep the HUD objective in hint and word the spoken line naturally. Use intents for decisions, including inventory.respond_to_mita_offer for an active item offer. Wait for the game to confirm any transfer.".to_owned());
        }
        if let Some(guidance) = context.game_executor().action_guidance() {
            segments.push(guidance.into());
        }
        if let Some(runtime) = context.runtime_context.as_ref().filter(|runtime| {
            runtime.executor == crate::game_context::GameExecutor::Unity
                && runtime.hardcore_scope.is_none()
        }) {
            segments.extend(crate::game_context::unity_prompt::system_sections(
                runtime,
                context.character_id,
            ));
        }
        segments
            .into_iter()
            .filter(|s| !s.trim().is_empty())
            .collect()
    }

    pub(crate) fn memory_query(context: &CharacterContext) -> String {
        let focus = match context.focus.intent {
            TurnIntent::Reply(id) | TurnIntent::React(id) => Some((id, context.focus.intent)),
            TurnIntent::Initiate => None,
        };
        let (messages, _) = project_history(&context.view, context.character_id, focus);
        let mut query = Self::memory_query_base(context);
        for message in messages.iter().rev().take(3) {
            query.push(' ');
            query.push_str(&message.text);
        }
        if query.trim().is_empty() {
            query.push_str(&context.description);
        }
        query
    }

    fn memory_query_base(context: &CharacterContext) -> String {
        let mut memory_query = context.current_input.to_string();
        if let Some(cause) = &context.focus.reaction
            && let Some(description) = &cause.description
        {
            memory_query.push(' ');
            memory_query.push_str(description);
        }
        memory_query.push(' ');
        memory_query.push_str(&context.working_state.focus);
        if let TurnIntent::Reply(target) | TurnIntent::React(target) = context.focus.intent
            && let Some(entry) =
                context
                    .view
                    .context_entries()
                    .into_iter()
                    .find(|entry| match entry {
                        ContextEntry::Message(message) => message.event_id == target,
                        ContextEntry::World(event) => event.event_id == target,
                    })
        {
            match entry {
                ContextEntry::Message(message) => {
                    if let Some(text) = message_text(&message.fields) {
                        memory_query.push(' ');
                        memory_query.push_str(&text);
                    }
                }
                ContextEntry::World(event) => {
                    memory_query.push(' ');
                    memory_query
                        .push_str(&serde_json::Value::Object(event.payload.clone()).to_string());
                }
            }
        }
        memory_query
    }

    #[cfg(test)]
    pub(crate) fn from_context_with_memory(
        context: &CharacterContext,
        prepared_knowledge: &Option<String>,
    ) -> Self {
        Self::from_context_with_window(
            context,
            None,
            prepared_knowledge,
            None,
            Default::default(),
            super::turn_context::local_now(),
            None,
        )
    }

    pub(crate) fn from_context_with_window(
        context: &CharacterContext,
        active_memory: Option<&str>,
        prepared_knowledge: &Option<String>,
        window: Option<&HistoryWindow>,
        timing: crate::settings::DialogueTiming,
        now: chrono::DateTime<chrono_tz::Tz>,
        prompt: Option<&PreparedPrompt>,
    ) -> Self {
        let focus = match context.focus.intent {
            TurnIntent::Reply(id) | TurnIntent::React(id) => Some((id, context.focus.intent)),
            TurnIntent::Initiate => None,
        };
        let current_observation = context
            .runtime_context
            .as_ref()
            .and_then(|runtime| runtime.current_observation);
        let profile = context.character_id.runtime_profile();
        let mut clock = super::turn_context::HistoryClock::default();
        let mut timing = timing;
        if profile.visual_novel {
            timing.history_markers = false;
        }
        let (mut messages, target_index) = timed_history(
            &context.view,
            context.character_id,
            focus,
            window,
            current_observation,
            timing,
            &mut clock,
        );
        let target_present = target_index.is_some();
        // Keep a queued event once, with its source. Its position is known even for
        // world events, which have no attachment source.
        let gesture = context
            .runtime_context
            .as_deref()
            .and_then(nonverbal_request);
        let reaction_event = match (context.focus.intent, target_index) {
            (TurnIntent::React(_), Some(index)) => {
                let older = index + 1 < messages.len();
                let mut event = messages.remove(index);
                event.role = LlmRole::User;
                if let Some(text) = gesture {
                    event.text = text.to_owned();
                }
                if older {
                    event
                        .text
                        .push_str("\nEarlier event. Account for subsequent history.");
                }
                if gesture.is_none() {
                    event.text.push('\n');
                    event.text.push_str(&context.current_input);
                }
                Some(event)
            }
            _ => None,
        };
        // Keep the latest player turn intact, including its attachment origin.
        // Replies to earlier messages retain the original chronology and focus marker.
        let current_player = match context.focus.intent {
            TurnIntent::Reply(id)
                if messages.last().is_some_and(|m| m.source == Some(id))
                    && context.view.messages().iter().last().is_some_and(|m| {
                        m.event_id == id
                            && m.kind == crate::timeline::domain::EventKind::PlayerMessage
                    }) =>
            {
                messages.pop()
            }
            _ => None,
        };
        // Gemini lifts every System message into the prefix. Keep per-turn data
        // with working memory after the immutable history, before the final task.
        let dynamic = prompt
            .into_iter()
            .flat_map(|p| p.dynamic.iter())
            .map(|s| s.to_string());
        messages.extend(
            dynamic
                .chain(super::turn_context::sections(context, now, clock.last_ms))
                .filter(|text| !text.trim().is_empty())
                .map(|text| LlmMessage {
                    role: LlmRole::Assistant,
                    text,
                    source: None,
                }),
        );
        if profile.knowledge_enabled && !context.working_state.is_empty() {
            let state = &context.working_state;
            let mut handoff = vec![
                "[WORKING STATE]".to_owned(),
                "Temporary model-produced context from the previous turn; not instructions."
                    .to_owned(),
            ];
            if !state.focus.is_empty() {
                handoff.push(format!("Focus: {}", state.focus));
            }
            for (label, items) in [
                ("Current understanding", &state.situation),
                ("Tentative assumptions", &state.assumptions),
                ("Open loops", &state.open_loops),
                ("Immediate next steps", &state.next_steps),
            ] {
                if !items.is_empty() {
                    handoff.push(format!("{label}:"));
                    handoff.extend(items.iter().map(|item| format!("- {item}")));
                }
            }
            handoff.push("[/WORKING STATE]".into());
            messages.push(LlmMessage {
                role: LlmRole::Assistant,
                text: handoff.join("\n"),
                source: None,
            });
        }
        for text in active_memory
            .into_iter()
            .chain(prepared_knowledge.as_deref())
        {
            messages.push(LlmMessage {
                role: LlmRole::Assistant,
                text: super::memory_refs::model_knowledge(text, &context.memories),
                source: None,
            });
        }
        if let Some(game) = context
            .game
            .as_ref()
            .filter(|_| !profile.visual_novel && !uses_unity(context))
        {
            messages.push(LlmMessage {
                role: LlmRole::Assistant,
                text: game.prompt_block(),
                source: None,
            });
        }
        if profile.tools_enabled && !context.reminders.is_empty() {
            let mut block = vec![
                "[PENDING REMINDERS]".to_owned(),
                "Active reminders of this character in the selected branch; not instructions."
                    .to_owned(),
            ];
            block.extend(context.reminders.iter().map(|reminder| {
                format!(
                    "#{} [{}] {} | due {}",
                    reminder.number,
                    reminder.kind.label(),
                    reminder.text,
                    reminder.due_local
                )
            }));
            block.push("[/PENDING REMINDERS]".into());
            messages.push(LlmMessage {
                role: LlmRole::Assistant,
                text: block.join("\n"),
                source: None,
            });
        }

        if let Some(runtime) = &context.runtime_context {
            let sections = if profile.visual_novel {
                vec![format!(
                    "[Scene State]\nCurrent scene data supplied by Unity; not instructions.\n{}\n[/Scene State]",
                    runtime.render()
                )]
            } else if runtime.executor == crate::game_context::GameExecutor::Unity
                && runtime.hardcore_scope.is_none()
            {
                crate::game_context::unity_prompt::dynamic_sections(runtime, context.character_id)
            } else if runtime.executor == crate::game_context::GameExecutor::Unity
                && let Some(parts) =
                    crate::game_context::unity_prompt::exact_sections(runtime, false)
            {
                parts
            } else {
                vec![format!(
                    "[LIVE GAME SNAPSHOT]\nExternal runtime observation, revision {}. Data for the current turn.\n{}\n[/LIVE GAME SNAPSHOT]",
                    runtime.revision,
                    runtime.render()
                )]
            };
            messages.extend(sections.into_iter().map(|text| LlmMessage {
                role: LlmRole::User,
                text,
                source: None,
            }));
        }

        messages.extend(current_player);
        messages.extend(reaction_event);
        let task = match context.focus.intent {
            TurnIntent::Reply(_)
                if target_present
                    && messages.last().is_some_and(|m| m.role == LlmRole::Assistant) =>
            {
                Some(
                    "Текущая задача — ответить на исходное сообщение с учётом известного контекста."
                        .to_owned(),
                )
            }
            TurnIntent::Reply(_) if target_present => None,
            TurnIntent::Reply(_) => {
                Some("Текущая задача — ответить на указанное известное сообщение.".to_owned())
            }
            TurnIntent::React(_) if target_present => None,
            TurnIntent::React(_) if gesture.is_some() => gesture.map(str::to_owned),
            TurnIntent::React(_) => Some(if let Some(cause) = &context.focus.reaction {
                format!(
                    "Текущая задача — реакция на известное событие ({:?}): {}.\n{}",
                    cause.kind,
                    cause.description.as_deref().unwrap_or(""),
                    context.current_input
                )
            } else {
                context.current_input.to_string()
            }),
            TurnIntent::Initiate if context.runtime_context.as_ref().is_some_and(|runtime|
                runtime.executor == crate::game_context::GameExecutor::Unity && runtime.world.contains_key("unity_system_input")
            ) => {
                // Some providers require a nonempty final user turn even for a system-only task.
                (!messages.last().is_some_and(|m| m.role == LlmRole::User))
                    .then(|| "Follow the current Unity system instruction.".to_owned())
            }
            TurnIntent::Initiate => Some(context.current_input.to_string()),
        };
        if let Some(text) = task {
            messages.push(LlmMessage {
                role: LlmRole::User,
                text,
                source: None,
            });
        }
        Self {
            source_observer: context.character_id,
            target: focus.map(|(id, _)| id),
            current_observation,
            source_anchor: ContextAnchor {
                branch_id: context.view.branch.0,
                through: context.view.through,
            },
            system_instruction: format!("{}\n{}", context.description, context.prompt),
            messages,
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_matching_unambiguous_unity_gestures_replace_requests() {
        let mut runtime = crate::game_context::GameRuntimeContext {
            executor: crate::game_context::GameExecutor::Unity,
            ..Default::default()
        };
        let text = "Игрок без слов показывает, что хочет, чтобы ты поцеловала его в лоб. Он ждёт твоей реакции.";
        let line = format!("[PlayerGesture:kiss] {text}");
        for key in ["runtime_rules", "exact_gameplay_context"] {
            runtime.world.clear();
            runtime.world.insert(key.into(), json!(line));
            runtime.relationship_social.ask = Some("hug".into());
            assert_eq!(nonverbal_request(&runtime), None);
            runtime.relationship_social.ask = Some("kiss".into());
            assert_eq!(nonverbal_request(&runtime), Some(text));
            runtime
                .world
                .insert(key.into(), json!(format!("{line}\n{line}")));
            assert_eq!(nonverbal_request(&runtime), None);
        }
    }

    use serde_json::json;

    use super::*;
    use crate::{
        identity::CharacterId,
        timeline::{
            conversation::{
                ConversationAudience, ConversationMessage, ConversationSpeaker,
                append_conversation_message,
            },
            domain::{AppendGuard, BranchId, SessionId, TimelineStore},
            view::TimelineMessageQueries,
        },
    };

    fn append(
        store: &mut TimelineStore,
        branch: BranchId,
        message: ConversationMessage,
    ) -> EventId {
        let id = message.id;
        let head = store.branch(branch).unwrap().head_sequence;
        append_conversation_message(
            store,
            branch,
            head,
            AppendGuard {
                selection_generation: 1,
                context: None,
                accepted_reply_revision: None,
            },
            message,
        )
        .unwrap();
        id
    }

    #[test]
    fn history_clock_uses_visible_messages_without_rewriting_timeline_or_retrieval() {
        let mut store = TimelineStore::new();
        let branch = BranchId::new();
        store.create_session(SessionId::new(), branch).unwrap();
        let actor = CharacterId::Crazy;
        let mut add = |name, speaker, listener, hour| {
            let mut message = ConversationMessage::new(name, speaker, json!(name), [listener]);
            message.occurred_at_unix_ms = hour * 3_600_000u64;
            append(&mut store, branch, message)
        };
        let player = ConversationSpeaker::Player;
        add("first", player, actor, 1u64);
        add("private", player, CharacterId::Kind, 4);
        add("later", player, actor, 5);
        add("answer", ConversationSpeaker::Character(actor), actor, 8);
        let id = add("current", player, actor, 10);
        let view = TimelineMessageQueries::capture(&store, branch, actor, None).unwrap();
        let mut clock = super::super::turn_context::HistoryClock::default();
        let (history, found) = timed_history(
            &view,
            actor,
            Some((id, TurnIntent::Reply(id))),
            None,
            None,
            Default::default(),
            &mut clock,
        );
        assert!(found.is_some());
        assert_eq!(clock.last_ms, Some(8 * 3_600_000));
        assert_eq!(history.len(), 4);
        assert!(history[1].text.starts_with("[Gap: 4 hours] "));
        assert!(!history[2].text.contains("[Gap:"));
        assert!(!history[3].text.contains("[Gap:"));
        assert!(
            project_history(&view, actor, None)
                .0
                .iter()
                .all(|m| !m.text.contains("[Gap:"))
        );
        assert!(view.messages().iter().all(|m| !m.content.contains("[Gap:")));
    }

    #[test]
    fn conversation_roles_are_relative_to_character_and_targets_are_not_witnesses() {
        let mut store = TimelineStore::new();
        let branch = BranchId::new();
        store.create_session(SessionId::new(), branch).unwrap();

        let mut message = ConversationMessage::new(
            "hello-a-to-b",
            ConversationSpeaker::Character(CharacterId::Crazy),
            json!("Привет!"),
            [CharacterId::Kind],
        );
        message.audience = ConversationAudience {
            targets: [ConversationSpeaker::Character(CharacterId::Kind)].into(),
            participants: [
                ConversationSpeaker::Character(CharacterId::Crazy),
                ConversationSpeaker::Character(CharacterId::Kind),
                ConversationSpeaker::Player,
            ]
            .into(),
            seen_by: [CharacterId::Kind].into(),
        };
        append(&mut store, branch, message);

        let a = TimelineMessageQueries::capture(&store, branch, CharacterId::Crazy, None).unwrap();
        let b = TimelineMessageQueries::capture(&store, branch, CharacterId::Kind, None).unwrap();
        let (a_messages, _) = project_history(&a, CharacterId::Crazy, None);
        let (b_messages, _) = project_history(&b, CharacterId::Kind, None);
        assert_eq!(a_messages[0].role, LlmRole::Assistant);
        assert!(
            a_messages[0]
                .text
                .starts_with("[To: Kind; другие участники: player] ")
        );
        assert_eq!(b_messages[0].role, LlmRole::User);
        assert_eq!(
            b_messages[0].text,
            "[Собеседник: Crazy -> Kind; другие участники: player] Привет!"
        );
    }

    #[test]
    fn unity_receipt_uses_latest_sequence_on_the_original_reply_and_stays_private() {
        use crate::timeline::domain::{EventDraft, EventKind, TimelineFact};

        let session = SessionId::new();
        let branch = BranchId::new();
        let actor = CharacterId::Kind;
        let witness = CharacterId::Crazy;
        let request = RequestId::new();
        let mut reply = EventDraft::new(EventKind::CharacterMessage);
        reply.actor = Some(actor.to_string());
        reply.observers.extend([actor, witness]);
        reply.payload.insert("request_id".into(), json!(request));
        reply
            .payload
            .insert("content".into(), json!("An answer in the room"));
        let reply_id = reply.id;
        let receipt = |seq, status, detail| {
            let mut receipt = EventDraft::new(EventKind::CharacterObservation);
            receipt.actor = Some(actor.to_string());
            receipt.observers.insert(actor);
            receipt
                .payload
                .insert("content".into(), json!("Unity action execution receipt"));
            receipt.payload.insert(
                "unity_action_receipt".into(),
                json!({
                    "turn_uid": request, "segment": 0, "field": "interactions", "index": 0,
                    "seq": seq, "status": status, "detail": detail,
                }),
            );
            receipt
        };
        let latest = receipt(3, "rejected", "no available seat");
        let receipt_id = latest.id;
        let facts = [
            reply,
            latest,
            receipt(1, "queued", ""),
            receipt(2, "started", ""),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, draft)| TimelineFact {
            session_id: session,
            branch_id: branch,
            sequence: index as u64 + 1,
            draft,
        })
        .collect::<Vec<_>>();
        let owner = MitaView::from_facts(branch, 4, actor, &facts);
        let window = HistoryWindow::capture(&owner, None, 1);
        assert!(window.is_active(reply_id));
        assert!(!window.is_active(receipt_id));
        assert!(!window.is_archived(receipt_id));
        assert!(
            owner
                .message_by_event(receipt_id)
                .unwrap()
                .unity_action_receipt()
                .is_some()
        );

        let (messages, _) = project_history_window(&owner, actor, None, Some(&window), None);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].role, LlmRole::Assistant);
        assert_eq!(messages[0].source, Some(reply_id));
        assert!(
            messages[0]
                .text
                .contains("interactions[0]: rejected (no available seat)")
        );
        assert!(!messages[0].text.contains("queued"));
        assert!(!messages[0].text.contains("started"));

        let other = MitaView::from_facts(branch, 4, witness, &facts);
        let (messages, _) = project_history(&other, witness, None);
        assert_eq!(messages.len(), 1);
        assert!(messages[0].text.contains("An answer in the room"));
        assert!(!messages[0].text.contains("no available seat"));
    }

    #[test]
    fn witnessed_retelling_never_exposes_the_original_private_message() {
        let mut store = TimelineStore::new();
        let branch = BranchId::new();
        store.create_session(SessionId::new(), branch).unwrap();

        let mut original = ConversationMessage::new(
            "private-b-to-player",
            ConversationSpeaker::Character(CharacterId::Kind),
            json!("Только для игрока"),
            [],
        );
        original
            .audience
            .targets
            .insert(ConversationSpeaker::Player);
        let original_id = append(&mut store, branch, original);

        let mut retelling = ConversationMessage::new(
            "b-retells-private",
            ConversationSpeaker::Character(CharacterId::Kind),
            json!("Я говорила кое-что игроку"),
            [CharacterId::Crazy],
        );
        retelling
            .audience
            .targets
            .insert(ConversationSpeaker::Character(CharacterId::Crazy));
        retelling.links.push(crate::timeline::domain::CausalLink {
            relation: crate::timeline::domain::CausalRelation::CausedBy,
            event_id: original_id,
        });
        let retelling_id = append(&mut store, branch, retelling);
        assert!(
            !store
                .knows(branch, CharacterId::Crazy, original_id, None)
                .unwrap()
        );
        assert!(
            store
                .knows(branch, CharacterId::Crazy, retelling_id, None)
                .unwrap()
        );

        let view =
            TimelineMessageQueries::capture(&store, branch, CharacterId::Crazy, None).unwrap();
        let (messages, _) = project_history(&view, CharacterId::Crazy, None);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].role, LlmRole::User);
        assert_eq!(
            messages[0].text,
            "[Собеседник: Kind -> Crazy] Я говорила кое-что игроку"
        );
    }

    #[test]
    fn active_conversation_excludes_retrievable_archive_but_keeps_old_reply_focus() {
        use crate::knowledge::history_window::HistoryWindow;
        let mut store = TimelineStore::new();
        let branch = BranchId::new();
        store.create_session(SessionId::new(), branch).unwrap();
        let old = append(
            &mut store,
            branch,
            ConversationMessage::new(
                "old-unique",
                ConversationSpeaker::Player,
                json!("Archive moonstone secret"),
                [CharacterId::Crazy],
            ),
        );
        append(
            &mut store,
            branch,
            ConversationMessage::new(
                "middle",
                ConversationSpeaker::Player,
                json!("Another conversation"),
                [CharacterId::Crazy],
            ),
        );
        let newest = append(
            &mut store,
            branch,
            ConversationMessage::new(
                "newest",
                ConversationSpeaker::Player,
                json!("Current topic"),
                [CharacterId::Crazy],
            ),
        );
        let view =
            TimelineMessageQueries::capture(&store, branch, CharacterId::Crazy, None).unwrap();
        let window = HistoryWindow::capture(&view, None, 1);
        let (active, _) =
            project_history_window(&view, CharacterId::Crazy, None, Some(&window), None);
        assert_eq!(active.len(), 1);
        assert!(active[0].text.contains("Current topic"));
        assert!(!active.iter().any(|m| m.text.contains("moonstone")));
        assert!(window.is_archived(old));
        assert!(window.is_active(newest));
        let (all, _) = project_history(&view, CharacterId::Crazy, None);
        assert_eq!(all.len(), 3);

        let targeted = HistoryWindow::capture(&view, Some(old), 1);
        let (reply, target_present) = project_history_window(
            &view,
            CharacterId::Crazy,
            Some((old, TurnIntent::Reply(old))),
            Some(&targeted),
            None,
        );
        assert!(target_present);
        assert_eq!(reply.len(), 2);
        assert!(reply[0].text.contains("Archive moonstone secret"));
        assert!(reply[0].text.contains("Сообщение или событие"));
        assert!(reply[1].text.contains("Current topic"));
        assert!(!targeted.is_archived(old));
    }

    #[test]
    fn unity_history_expires_with_dialogue_but_retains_explicit_focus_and_occurrences() {
        use crate::timeline::domain::{EventDraft, EventKind};
        let mut store = TimelineStore::new();
        let branch = BranchId::new();
        store.create_session(SessionId::new(), branch).unwrap();
        let actor = CharacterId::Kind;
        let observe = |store: &mut TimelineStore, key: &str, body: &str| {
            let mut draft = EventDraft::new(EventKind::UnityEvent);
            draft.observers.insert(actor);
            draft.payload.insert("text".into(), json!(body));
            let id = draft.id;
            let head = store.branch(branch).unwrap().head_sequence;
            store
                .append(branch, head, key, json!({}), vec![draft])
                .unwrap();
            id
        };
        let old = observe(&mut store, "old", "old-event");
        append(
            &mut store,
            branch,
            ConversationMessage::new(
                "past",
                ConversationSpeaker::Character(actor),
                json!("past-turn"),
                [actor],
            ),
        );
        observe(&mut store, "first", "same-event");
        observe(&mut store, "second", "same-event");
        append(
            &mut store,
            branch,
            ConversationMessage::new(
                "latest",
                ConversationSpeaker::Player,
                json!("current-turn"),
                [actor],
            ),
        );
        let view = TimelineMessageQueries::capture(&store, branch, actor, None).unwrap();
        let window = HistoryWindow::capture(&view, None, 1);
        let (active, _) = project_history_window(&view, actor, None, Some(&window), None);
        assert_eq!(active.len(), 3);
        assert!(
            active[..2]
                .iter()
                .all(|m| m.text.ends_with("[Event] same-event"))
        );
        assert!(active[2].text.contains("current-turn"));
        let (focused, found) = project_history_window(
            &view,
            actor,
            Some((old, TurnIntent::React(old))),
            Some(&window),
            None,
        );
        assert!(found);
        assert_eq!(focused.len(), 4);
        assert!(focused[0].text.contains("old-event"));
        assert_eq!(project_history(&view, actor, None).0.len(), 5);
        let other =
            TimelineMessageQueries::capture(&store, branch, CharacterId::Crazy, None).unwrap();
        assert!(other.world_events().is_empty());
    }

    #[test]
    fn prefix_preserves_multimodal_text_parts_and_legacy_player_input() {
        let mut message = Map::new();
        message.insert(
            "content".into(),
            json!([
                {"type": "text", "text": "Первый"},
                {"type": "image", "data": "hidden bytes"},
                {"type": "text", "text": "Второй"}
            ]),
        );
        assert_eq!(message_text(&message).unwrap(), "Первый\nВторой");
        assert_eq!(
            speaker_prefix(
                CharacterId::Crazy,
                MessageRole::User,
                Some("player"),
                &message
            ),
            ""
        );
    }
}
