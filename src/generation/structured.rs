use std::sync::Arc;

use crate::generation_contract::{ProviderFailureDetail, object_or_json_string};
pub use crate::generation_contract::{ResponseSegment, SegmentIntent};
use crate::reminder_contract::{
    MAX_TEXT_BYTES, ReminderRequest, ReminderToolCommand, parse_repeat,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{GenerationError, GenerationObserver, ResponseEffect};
pub use crate::character_state::CharacterWorkingState as WorkingState;
use crate::games::ModelGameAction;
use crate::{
    character_state::CharacterStateDelta,
    memory::{MemoryCommand, MemoryId, MemoryPriority, MemoryRelation},
};
use uuid::Uuid;

pub const RESPONSE_PROTOCOL_VERSION: u32 = 3;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResponseMode {
    Speech,
    ExactGameplay,
    GameMasterObservation,
}

pub use crate::generation_contract::ModelMemoryAddPolicy;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ToolCall {
    pub name: String,
    #[serde(default, deserialize_with = "object_or_json_string")]
    pub args: Map<String, Value>,
    #[serde(skip)]
    pub native_origin: Option<NativeToolOrigin>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum NativeToolOrigin {
    OpenAi { id: String },
    Gemini { model_content: Value },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct StructuredResponse {
    pub reasoning: Option<String>,
    pub image_description: Option<String>,
    pub segments: Vec<ResponseSegment>,
    pub secret_exposed: Option<bool>,
    pub attitude_change: f64,
    pub boredom_change: f64,
    pub stress_change: f64,
    pub memory_add: Option<Vec<String>>,
    pub memory_update: Option<Vec<String>>,
    pub memory_delete: Option<Vec<String>>,
    pub memory_merge: Option<Vec<String>>,
    pub reminder_add: Option<Vec<String>>,
    pub reminder_delete: Option<Vec<String>>,
    pub timer_add: Option<Vec<String>>,
    pub entities: Option<Vec<String>>,
    pub relations: Option<Vec<String>>,
    pub tool_call: Option<ToolCall>,
    pub custom_fields: Option<Map<String, Value>>,
    pub working_state: Option<WorkingState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state_update: Option<crate::relationships::StateUpdate>,
}

impl StructuredResponse {
    pub fn spoken(text: impl Into<String>) -> Self {
        Self {
            segments: vec![ResponseSegment::spoken(text)],
            ..Self::default()
        }
    }

    pub fn parse(raw: &str) -> Result<Self, GenerationError> {
        Self::parse_for(raw, ResponseMode::Speech)
    }

    pub(super) fn parse_for<'a>(
        raw: &str,
        scope: impl Into<super::memory_refs::ResponseScope<'a>>,
    ) -> Result<Self, GenerationError> {
        Self::parse_for_observed(raw, scope, None)
    }

    pub(super) fn parse_for_observed<'a>(
        raw: &str,
        scope: impl Into<super::memory_refs::ResponseScope<'a>>,
        mut observer: Option<&mut dyn GenerationObserver>,
    ) -> Result<Self, GenerationError> {
        let super::memory_refs::ResponseScope { mode, records } = scope.into();
        let raw = raw.trim();
        let body = raw
            .split_once('\n')
            .and_then(|(header, rest)| {
                let tag = header.trim_end().strip_prefix("```")?;
                if !tag.is_empty() && !tag.eq_ignore_ascii_case("json") {
                    return None;
                }
                let (body, end) = rest.rsplit_once('\n')?;
                (end.trim() == "```").then_some(body)
            })
            .unwrap_or(raw);
        let mut result: Self = serde_json::from_str(body).map_err(|error| {
            let detail = match error.classify() {
                serde_json::error::Category::Eof if body.trim().is_empty() => {
                    ProviderFailureDetail::MissingAnswer
                }
                serde_json::error::Category::Eof => ProviderFailureDetail::IncompleteAnswerJson,
                serde_json::error::Category::Data => ProviderFailureDetail::InvalidAnswerSchema,
                _ => ProviderFailureDetail::InvalidAnswerJson,
            };
            if let Some(observer) = &mut observer {
                observer.failure_detail(detail);
            } else {
                tracing::warn!(target: "neuromita::diagnostics::generation",
                    detail = ?detail, line = error.line(), column = error.column(),
                    "invalid structured response v3");
            }
            GenerationError::Response(format!("invalid structured response v3: {error}"))
        })?;
        if mode == ResponseMode::GameMasterObservation
            && !serde_json::from_str::<Value>(body).is_ok_and(|value| value["segments"].is_array())
        {
            if let Some(observer) = &mut observer {
                observer.failure_detail(ProviderFailureDetail::InvalidAnswerSchema);
            }
            return Err(GenerationError::Response(
                "GameMaster observation requires explicit segments".into(),
            ));
        }
        if !records.is_empty()
            && (result.memory_update.is_some()
                || result.memory_delete.is_some()
                || result.memory_merge.is_some())
            && let Err(error) = super::memory_refs::MemoryRefs::new(records).resolve(&mut result)
        {
            if mode == ResponseMode::GameMasterObservation
                || result.tool_call.is_some()
                || result.full_text().trim().is_empty()
            {
                return Err(error);
            }
            // An add may replace a deleted fact. Never apply half of a failed memory batch.
            result.memory_add = None;
            result.memory_update = None;
            result.memory_delete = None;
            result.memory_merge = None;
            tracing::warn!(target: "neuromita::diagnostics::generation",
                "discarded memory changes with an unresolved reference; preserving speech");
        }
        result.validate_for(mode).inspect_err(|error| {
            if let Some(observer) = &mut observer {
                let detail = if matches!(error, GenerationError::EmptySpoken) {
                    ProviderFailureDetail::MissingAnswer
                } else {
                    ProviderFailureDetail::InvalidAnswerSchema
                };
                observer.failure_detail(detail);
            }
        })?;
        Ok(result)
    }

    pub fn validate(&self) -> Result<(), GenerationError> {
        self.validate_for(ResponseMode::Speech)
    }

    pub(crate) fn validate_for(&self, mode: ResponseMode) -> Result<(), GenerationError> {
        if let Some(update) = &self.state_update
            && (mode == ResponseMode::GameMasterObservation
                || self.tool_call.is_some()
                || !update.relationships.valid())
        {
            return Err(GenerationError::Response(
                "invalid relationship update".into(),
            ));
        }
        let has_spoken_text = !self.full_text().trim().is_empty();
        // Exact gameplay permits a deliberate silent action. Whitespace is a malformed
        // spoken turn and must go through the same bounded repair as missing speech.
        let has_gameplay_action = mode == ResponseMode::ExactGameplay
            && self.segments.iter().all(|segment| segment.text.is_empty())
            && self.segments.iter().any(|segment| {
                segment
                    .intents
                    .iter()
                    .any(|intent| intent.kind != "hint.show")
                    || segment
                        .emotions
                        .iter()
                        .chain(&segment.animations)
                        .chain(&segment.idle_animations)
                        .any(|value| !value.trim().is_empty())
            });
        if mode != ResponseMode::GameMasterObservation && !has_spoken_text && !has_gameplay_action {
            return Err(GenerationError::EmptySpoken);
        }
        if self.segments.iter().any(|segment| {
            segment
                .intents
                .iter()
                .any(|intent| intent.kind.trim().is_empty())
        }) {
            return Err(GenerationError::Response(
                "structured intent has empty type".into(),
            ));
        }
        if self.segments.iter().any(|segment| {
            segment.target.as_deref().is_some_and(|target| {
                !target.eq_ignore_ascii_case("player")
                    && !crate::identity::CharacterId::ALL
                        .iter()
                        .any(|character| target.eq_ignore_ascii_case(character.as_str()))
            })
        }) {
            return Err(GenerationError::Response(
                "structured segment names an unknown speech recipient".into(),
            ));
        }
        if self
            .working_state
            .as_ref()
            .is_some_and(|state| !state.is_valid())
        {
            return Err(GenerationError::Response(
                "working state exceeds its bounded handoff budget".into(),
            ));
        }
        for delta in [
            self.attitude_change,
            self.boredom_change,
            self.stress_change,
        ] {
            if !delta.is_finite() {
                return Err(GenerationError::Response(
                    "nonfinite character state delta".into(),
                ));
            }
        }
        self.memory_commands()?;
        Ok(())
    }

    pub(crate) fn reminder_requests(&self) -> Result<Vec<ReminderRequest>, GenerationError> {
        let invalid = |reason: &str| {
            GenerationError::Response(format!("invalid reminder operation: {reason}"))
        };
        let mut requests = Vec::new();
        for raw in self.reminder_add.iter().flatten() {
            let (due, text) = raw
                .split_once('|')
                .ok_or_else(|| invalid("reminder_add requires due_iso|text"))?;
            let due = due.trim();
            let text = text.trim();
            if due.is_empty() || text.is_empty() || text.len() > MAX_TEXT_BYTES {
                return Err(invalid(
                    "reminder_add requires nonempty due and bounded text",
                ));
            }
            requests.push(ReminderRequest::StructuredAdd {
                due_iso: due.to_owned(),
                text: text.to_owned(),
            });
        }
        for raw in self.timer_add.iter().flatten() {
            let (delay, instruction) = raw
                .split_once('|')
                .ok_or_else(|| invalid("timer_add requires delay_seconds|instruction"))?;
            let delay = delay
                .trim()
                .parse::<f64>()
                .map_err(|_| invalid("timer_add delay is not a number"))?;
            let instruction = instruction.trim();
            if !delay.is_finite() || delay <= 0.0 || instruction.is_empty() {
                return Err(invalid("timer_add requires positive delay and instruction"));
            }
            if instruction.len() > MAX_TEXT_BYTES {
                return Err(invalid("timer_add instruction is too large"));
            }
            requests.push(ReminderRequest::StructuredTimer {
                delay_seconds: delay,
                instruction: instruction.to_owned(),
            });
        }
        for raw in self.reminder_delete.iter().flatten() {
            let number = raw
                .trim()
                .parse::<u64>()
                .map_err(|_| invalid("reminder_delete requires a positive numeric N"))?;
            if number == 0 {
                return Err(invalid("reminder_delete requires a positive numeric N"));
            }
            requests.push(ReminderRequest::StructuredDelete { number });
        }
        if let Some(tool) = &self.tool_call {
            if tool.name.trim() != "reminder" {
                return Err(invalid("only the reminder tool is supported"));
            }
            requests.push(ReminderRequest::Tool(parse_reminder_tool_args(&tool.args)?));
        }
        if requests.len() > 32 {
            return Err(invalid("too many reminder operations in one response"));
        }
        Ok(requests)
    }

    fn memory_commands(&self) -> Result<Vec<MemoryCommand>, GenerationError> {
        self.memory_commands_with_policy(ModelMemoryAddPolicy::Ordinary, &[])
    }

    fn memory_commands_with_policy(
        &self,
        policy: ModelMemoryAddPolicy,
        links: &[String],
    ) -> Result<Vec<MemoryCommand>, GenerationError> {
        policy.validate()?;
        let invalid =
            |reason: &str| GenerationError::Response(format!("invalid memory operation: {reason}"));
        let total = [
            &self.memory_add,
            &self.memory_update,
            &self.memory_delete,
            &self.memory_merge,
        ]
        .iter()
        .map(|items| items.as_ref().map_or(0, Vec::len))
        .sum::<usize>();
        if total > 16 {
            return Err(invalid("too many operations in one response"));
        }
        let parse_id = |text: &str| -> Result<MemoryId, GenerationError> {
            Uuid::parse_str(text.trim())
                .map(MemoryId)
                .map_err(|_| invalid("expected stable UUID identity"))
        };
        let priority = |text: &str| -> Option<MemoryPriority> {
            match text.trim().to_ascii_lowercase().as_str() {
                "low" => Some(MemoryPriority::Low),
                "normal" => Some(MemoryPriority::Normal),
                "high" => Some(MemoryPriority::High),
                "critical" => Some(MemoryPriority::Critical),
                _ => None,
            }
        };
        let validate_text = |text: &str| -> Result<String, GenerationError> {
            let content = text.trim();
            if content.is_empty() || content.chars().count() > 2000 {
                return Err(invalid("content must contain 1-2000 characters"));
            }
            Ok(content.to_owned())
        };
        let mut commands = Vec::new();
        if links.len() > 16 {
            return Err(invalid("too many inline relations"));
        }
        let mut grouped = vec![Vec::new(); self.memory_add.as_ref().map_or(0, Vec::len)];
        for raw in links {
            let (index, triple) = raw
                .split_once('|')
                .ok_or_else(|| invalid("missing memory_add index"))?;
            let group = index
                .trim()
                .parse::<usize>()
                .ok()
                .and_then(|n| n.checked_sub(1))
                .and_then(|i| grouped.get_mut(i))
                .ok_or_else(|| invalid("unknown memory_add index"))?;
            let link =
                MemoryRelation::parse_triple(triple).ok_or_else(|| invalid("invalid relation"))?;
            if group.contains(&link) {
                return Err(invalid("duplicate relation"));
            }
            group.push(link);
        }
        for (raw, relations) in self.memory_add.iter().flatten().zip(grouped) {
            let (priority, content) = raw
                .split_once('|')
                .and_then(|(tag, text)| priority(tag).map(|p| (p, text)))
                .unwrap_or((MemoryPriority::Normal, raw.as_str()));
            if raw.trim().starts_with("island:") {
                return Err(invalid("island upsert not implemented"));
            }
            let content = validate_text(content)?;
            if !relations.is_empty() {
                let threshold_per_mille = match policy {
                    ModelMemoryAddPolicy::Ordinary => None,
                    ModelMemoryAddPolicy::Lexical {
                        threshold_per_mille,
                    } => Some(threshold_per_mille),
                };
                commands.push(MemoryCommand::AddWithRelations {
                    priority,
                    content,
                    threshold_per_mille,
                    relations,
                });
                continue;
            }
            commands.push(match policy {
                ModelMemoryAddPolicy::Ordinary => MemoryCommand::Add { priority, content },
                ModelMemoryAddPolicy::Lexical {
                    threshold_per_mille,
                } => MemoryCommand::AddLexicallyDeduplicated {
                    priority,
                    content,
                    threshold_per_mille,
                },
            });
        }
        for raw in self.memory_update.iter().flatten() {
            let (id, remainder) = raw
                .split_once('|')
                .ok_or_else(|| invalid("update requires ID|content"))?;
            let id = parse_id(id)?;
            let (priority, content) = remainder
                .split_once('|')
                .and_then(|(tag, text)| priority(tag).map(|p| (Some(p), text)))
                .unwrap_or((None, remainder));
            commands.push(MemoryCommand::Update {
                id,
                priority,
                content: validate_text(content)?,
            });
        }
        for raw in self.memory_delete.iter().flatten() {
            commands.push(MemoryCommand::SoftDelete { id: parse_id(raw)? });
        }
        for raw in self.memory_merge.iter().flatten() {
            let (ids, content) = raw
                .split_once(':')
                .map_or((raw.as_str(), None), |(ids, text)| (ids, Some(text)));
            let mut parts = ids.split(',');
            let target = parse_id(parts.next().unwrap_or(""))?;
            let sources = parts.map(parse_id).collect::<Result<Vec<_>, _>>()?;
            if sources.is_empty() {
                return Err(invalid("merge requires at least two IDs"));
            }
            commands.push(MemoryCommand::Merge {
                target,
                sources,
                content: content.map(validate_text).transpose()?,
            });
        }
        Ok(commands)
    }

    pub fn proposed_effects(&self) -> Result<Vec<ResponseEffect>, GenerationError> {
        self.proposed_effects_with_memory_policy(ModelMemoryAddPolicy::Ordinary)
    }

    /// Translates only model-proposed `memory_add` under the request's captured policy.
    /// Updates, deletes, merges, user edits and seed instructions remain unchanged.
    pub fn proposed_effects_with_memory_policy(
        &self,
        policy: ModelMemoryAddPolicy,
    ) -> Result<Vec<ResponseEffect>, GenerationError> {
        self.proposed_effects_for(policy, crate::game_context::GameExecutor::Native, &[])
    }

    pub(crate) fn filter_unavailable_relationships(
        &mut self,
        context: &crate::character::CharacterContext,
    ) {
        if self.state_update.is_some()
            && context.game_executor() == crate::game_context::GameExecutor::Unity
            && context
                .runtime_context
                .as_ref()
                .is_some_and(|game| game.qualitative_relationships)
            && !context.player_relationship_enabled()
        {
            self.state_update = None;
            tracing::warn!(target: "neuromita::diagnostics::acceptance",
                reason = "relationship_update_not_negotiated",
                "ignored unsolicited relationship update on a read-only Personal turn");
        }
    }

    pub(crate) fn proposed_effects_for(
        &self,
        policy: ModelMemoryAddPolicy,
        executor: crate::game_context::GameExecutor,
        links: &[String],
    ) -> Result<Vec<ResponseEffect>, GenerationError> {
        policy.validate()?;
        let change = CharacterStateDelta {
            attitude: self.attitude_change,
            boredom: self.boredom_change,
            stress: self.stress_change,
        };
        let mut effects = Vec::new();
        if !change.is_empty() {
            effects.push(ResponseEffect::ChangeCharacterState(change));
        }
        if let Some(state) = &self.working_state {
            effects.push(ResponseEffect::ReplaceWorkingState(state.clone()));
        }
        if let Some(update) = &self.state_update {
            if executor != crate::game_context::GameExecutor::Unity || !update.relationships.valid()
            {
                return Err(GenerationError::Response(
                    "unsupported relationship update".into(),
                ));
            }
            effects.push(ResponseEffect::UpdatePlayerRelationship(
                update.relationships.clone(),
            ));
        }
        let memory = self.memory_commands_with_policy(policy, links)?;
        if !memory.is_empty() {
            effects.push(ResponseEffect::MutateMemory(memory));
        }
        if executor == crate::game_context::GameExecutor::Native {
            let game = self.game_actions()?;
            if !game.is_empty() {
                effects.push(ResponseEffect::Game(game));
            }
        }
        let reminders = self.reminder_requests()?;
        if !reminders.is_empty() {
            effects.push(ResponseEffect::MutateReminders(reminders));
        }
        Ok(effects)
    }

    /// Parse the executable game subset of a response. The order is the order
    /// in which the owner will validate and apply the actions.
    pub fn game_actions(&self) -> Result<Vec<ModelGameAction>, GenerationError> {
        let mut actions = Vec::new();
        for segment in &self.segments {
            if let Some(start) = &segment.start_game {
                actions.push(ModelGameAction::parse_start(start).ok_or_else(|| {
                    GenerationError::Response("unsupported start_game identifier".into())
                })?);
            }
            if let Some(end) = &segment.end_game {
                actions.push(ModelGameAction::parse_end(end).ok_or_else(|| {
                    GenerationError::Response("unsupported end_game identifier".into())
                })?);
            }
            for command in &segment.commands {
                actions.push(ModelGameAction::parse_command(command).ok_or_else(|| {
                    GenerationError::Response(format!(
                        "unsupported structured command: {}",
                        command.chars().take(64).collect::<String>()
                    ))
                })?);
            }
        }
        if actions.len() > 24 {
            return Err(GenerationError::Response(
                "too many game commands in one response".into(),
            ));
        }
        Ok(actions)
    }

    pub fn full_text(&self) -> Arc<str> {
        Arc::from(
            self.segments
                .iter()
                .map(|segment| segment.text.trim())
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join(" "),
        )
    }

    pub(crate) fn normalize_segment_hints(&mut self) -> Result<(), GenerationError> {
        for segment in &mut self.segments {
            let mut hint = segment.hint.as_deref().map(str::trim);
            if hint == Some("") {
                return Err(GenerationError::Response("segment hint is empty".into()));
            }
            for intent in segment
                .intents
                .iter()
                .filter(|intent| intent.kind == "hint.show")
            {
                let text = ["text", "message", "value"]
                    .iter()
                    .find_map(|key| intent.payload.get(*key).and_then(Value::as_str))
                    .map(str::trim)
                    .filter(|text| !text.is_empty() && intent.payload.len() == 1)
                    .ok_or_else(|| {
                        GenerationError::Response(
                            "hint.show requires one nonempty text value".into(),
                        )
                    })?;
                if hint.is_some_and(|hint| hint != text) {
                    return Err(GenerationError::Response(
                        "conflicting hints in one segment".into(),
                    ));
                }
                hint = Some(text);
            }
            segment.hint = hint.map(str::to_owned);
            segment.intents.retain(|intent| intent.kind != "hint.show");
        }
        Ok(())
    }

    pub fn ensure_supported_effects(&self) -> Result<(), GenerationError> {
        self.ensure_supported_effects_for(crate::game_context::GameExecutor::Native)
    }

    pub(crate) fn ensure_supported_effects_for(
        &self,
        executor: crate::game_context::GameExecutor,
    ) -> Result<(), GenerationError> {
        use crate::game_context::GameExecutor;

        if (executor == GameExecutor::Native
            && self
                .segments
                .iter()
                .any(ResponseSegment::has_unsupported_non_game_content))
            || self.image_description.is_some()
            || self.secret_exposed.is_some()
            || self.entities.is_some()
            || self.relations.is_some()
            || self.custom_fields.is_some()
        {
            return Err(GenerationError::Response(
                "structured response contains fields without an enabled executor".into(),
            ));
        }
        match executor {
            GameExecutor::Native => {
                self.game_actions()?;
            }
            GameExecutor::Unity | GameExecutor::Novel => {
                if self.segments.len() > 64
                    || self.segments.iter().any(|segment| {
                        segment.intents.len() > 24
                            || segment.intents.iter().any(|intent| intent.kind.len() > 128)
                    })
                    || serde_json::to_vec(&self.segments)
                        .map_or(true, |data| data.len() > 64 * 1024)
                {
                    return Err(GenerationError::Response(
                        "Unity response exceeds action limits".into(),
                    ));
                }
            }
        }
        self.reminder_requests()?;
        Ok(())
    }
}

fn parse_reminder_tool_args(
    args: &Map<String, Value>,
) -> Result<ReminderToolCommand, GenerationError> {
    let invalid =
        |reason: &str| GenerationError::Response(format!("invalid reminder tool call: {reason}"));
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("action is required"))?
        .trim()
        .to_ascii_lowercase();
    let string = |key: &str| -> Result<Option<String>, GenerationError> {
        match args.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(value)) => Ok(Some(value.clone())),
            Some(_) => Err(invalid(&format!("{key} must be a string"))),
        }
    };
    let number = |key: &str| -> Result<Option<u64>, GenerationError> {
        match args.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Number(value)) => value
                .as_u64()
                .filter(|value| *value > 0)
                .map(Some)
                .ok_or_else(|| invalid(&format!("{key} must be a positive integer"))),
            Some(_) => Err(invalid(&format!("{key} must be a positive integer"))),
        }
    };
    match action.as_str() {
        "list" => Ok(ReminderToolCommand::List),
        "add" => {
            let text = string("text")?.ok_or_else(|| invalid("text is required"))?;
            let due = string("due")?.ok_or_else(|| invalid("due is required"))?;
            let repeat = string("repeat")?
                .map(|value| parse_repeat(&value))
                .transpose()
                .map_err(|error| invalid(&error.to_string()))?;
            Ok(ReminderToolCommand::Add { text, due, repeat })
        }
        "timer" => {
            let instruction =
                string("instruction")?.ok_or_else(|| invalid("instruction is required"))?;
            let delay = args
                .get("delay_seconds")
                .and_then(Value::as_f64)
                .ok_or_else(|| invalid("delay_seconds is required"))?;
            if !delay.is_finite() || delay <= 0.0 {
                return Err(invalid("delay_seconds must be a positive finite number"));
            }
            Ok(ReminderToolCommand::Timer {
                instruction,
                delay_seconds: delay,
            })
        }
        "delete" => Ok(ReminderToolCommand::Delete {
            number: number("n")?.ok_or_else(|| invalid("n is required"))?,
        }),
        "update" => {
            let number = number("n")?.ok_or_else(|| invalid("n is required"))?;
            let text = string("text")?;
            let due = string("due")?;
            let repeat = string("repeat")?
                .map(|value| parse_repeat(&value))
                .transpose()
                .map_err(|error| invalid(&error.to_string()))?;
            if text.is_none() && due.is_none() && repeat.is_none() {
                return Err(invalid("update requires text, due or repeat"));
            }
            Ok(ReminderToolCommand::Update {
                number,
                text,
                due,
                repeat,
            })
        }
        other => Err(invalid(&format!("unknown action '{other}'"))),
    }
}

pub(crate) fn gemini_message_schema() -> Value {
    serde_json::from_str(include_str!("structured_message_gemini.json"))
        .expect("checked-in Gemini schema derived from Python v3")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn accepts_one_complete_json_fence_and_keeps_schema_validation() {
        let body = r#"{"segments":[{"text":"ok","emotions":["smile"]}],"attitude_change":0.5,"boredom_change":-0.2,"stress_change":0}"#;
        for tag in ["json", "JSON", ""] {
            let fenced = format!("```{tag}\r\n{body}\r\n```\n");
            let parsed = StructuredResponse::parse(&fenced).unwrap();
            assert_eq!(parsed.full_text().as_ref(), "ok");
            assert_eq!(parsed.segments[0].emotions, ["smile"]);
            assert_eq!(parsed.attitude_change, 0.5);
        }
        for invalid in [
            format!("prefix\n```json\n{body}\n```"),
            format!("```json\n{body}\n```\nsuffix"),
            format!("```json\n{body}"),
            format!("```json\n{body}\n```\n```json\n{body}\n```"),
            "```json\n{\"unexpected\":true}\n```".to_owned(),
        ] {
            assert!(StructuredResponse::parse(&invalid).is_err());
        }
    }

    #[test]
    fn parse_python_v3_text_and_preserve_order() {
        let parsed =
            StructuredResponse::parse(r#"{"segments":[{"text":"Привет"},{"text":"мир"}]}"#)
                .unwrap();
        assert_eq!(parsed.full_text().as_ref(), "Привет мир");
        assert_eq!(RESPONSE_PROTOCOL_VERSION, 3);
        parsed.ensure_supported_effects().unwrap();
    }

    #[test]
    fn structured_fields_roundtrip_without_executing_actions() {
        let data = json!({
            "segments": [{"text":"hello", "intents":[{"type":"inventory.collect", "payload":"{\"object\":\"apple\"}"}],
                "emotions":["happy"], "target":"Kind"}],
            "memory_add":["high|Player prefers tea"],
            "tool_call":{"name":"search", "args":"{\"query\":\"tea\"}"},
            "working_state":{"focus":"conversation"}
        });
        let parsed = StructuredResponse::parse(&data.to_string()).unwrap();
        assert_eq!(parsed.segments[0].intents[0].payload["object"], "apple");
        assert_eq!(parsed.tool_call.as_ref().unwrap().args["query"], "tea");
        assert!(parsed.ensure_supported_effects().is_err());
        assert_eq!(
            serde_json::to_value(&parsed).unwrap()["segments"][0]["target"],
            "Kind"
        );
    }

    #[test]
    fn missing_segment_text_is_invalid_even_when_other_segments_are_valid() {
        assert!(StructuredResponse::parse(r#"{"segments":[{}, {"text":"valid"}]}"#).is_err());
    }

    #[test]
    fn rejects_malformed_or_unimplemented_effects() {
        for data in [
            r#"{"segments":[]}"#,
            r#"{"segments":[{"text":" "}]}"#,
            r#"{"segments":[{"text":"hi","unexpected_action":true}]}"#,
            r#"{"segments":[{"text":"hi"}],"tool_call":{"name":"search","args":"not-json"}}"#,
            "plain text",
        ] {
            assert!(StructuredResponse::parse(data).is_err(), "{data}");
        }
        let proposed =
            StructuredResponse::parse(r#"{"segments":[{"text":"hello", "commands":["run"]}]}"#)
                .unwrap();
        assert!(proposed.ensure_supported_effects().is_err());
    }

    #[test]
    fn state_changes_are_supported_but_other_side_effects_are_not() {
        let response = StructuredResponse::parse(
            r#"{"segments":[{"text":"hi"}],"attitude_change":1.25,"stress_change":-2.5}"#,
        )
        .unwrap();
        response.ensure_supported_effects().unwrap();
        assert!(matches!(response.proposed_effects().unwrap().as_slice(),
            [ResponseEffect::ChangeCharacterState(delta)] if delta.attitude == 1.25 && delta.stress == -2.5
        ));
        let unsupported = StructuredResponse::parse(
            r#"{"segments":[{"text":"hi"}],"attitude_change":1,"memory_add":["remember"]}"#,
        )
        .unwrap();
        unsupported.ensure_supported_effects().unwrap();
        assert!(matches!(
            unsupported.proposed_effects().unwrap().last(),
            Some(ResponseEffect::MutateMemory(_))
        ));
    }

    #[test]
    fn working_state_is_a_typed_replacement_not_a_textual_command() {
        let response = StructuredResponse::parse(
            r#"{"segments":[{"text":"hi"}],"working_state":{"focus":"Resolve the question","next_steps":["Ask a follow-up"]}}"#,
        ).unwrap();
        response.ensure_supported_effects().unwrap();
        assert!(
            matches!(response.proposed_effects().unwrap().as_slice(), [ResponseEffect::ReplaceWorkingState(state)] if state.focus == "Resolve the question")
        );
        let clear = StructuredResponse::parse(r#"{"segments":[{"text":"hi"}],"working_state":{}}"#)
            .unwrap();
        assert!(
            matches!(clear.proposed_effects().unwrap().as_slice(), [ResponseEffect::ReplaceWorkingState(state)] if state.is_empty())
        );
        assert!(
            StructuredResponse::parse(
                &serde_json::json!({
                    "segments":[{"text":"hi"}],
                    "working_state":{"focus":"z".repeat(601)}
                })
                .to_string()
            )
            .is_err()
        );
        StructuredResponse::parse(r#"{"segments":[{"text":"hi"}],"memory_add":["normal|later"]}"#)
            .unwrap()
            .ensure_supported_effects()
            .unwrap();
    }

    #[test]
    fn explicit_model_memory_policy_changes_only_adds_and_is_immutable() {
        let id = Uuid::from_u128(42);
        let response = StructuredResponse::parse(
            &json!({
                "segments": [{"text":"ok"}],
                "memory_add": ["high|Кошка любит молоко", "normal|Новая память"],
                "memory_update": [format!("{id}|low|Player prefers tea")],
                "memory_delete": [id.to_string()]
            })
            .to_string(),
        )
        .unwrap();

        let original = response.proposed_effects().unwrap();
        assert!(
            matches!(&original[0], ResponseEffect::MutateMemory(commands)
            if matches!(&commands[0], MemoryCommand::Add { priority: MemoryPriority::High, .. })
            && matches!(&commands[2], MemoryCommand::Update { id: MemoryId(value), .. } if *value == id)
            && matches!(&commands[3], MemoryCommand::SoftDelete { id: MemoryId(value) } if *value == id))
        );

        let lexical = response
            .proposed_effects_with_memory_policy(ModelMemoryAddPolicy::Lexical {
                threshold_per_mille: 800,
            })
            .unwrap();
        assert!(matches!(&lexical[0], ResponseEffect::MutateMemory(commands)
        if matches!(&commands[0], MemoryCommand::AddLexicallyDeduplicated {
            priority: MemoryPriority::High, threshold_per_mille: 800, ..
        }) && matches!(&commands[1], MemoryCommand::AddLexicallyDeduplicated {
            priority: MemoryPriority::Normal, threshold_per_mille: 800, ..
        }) && commands[2..] == match &original[0] {
            ResponseEffect::MutateMemory(commands) => commands[2..].to_vec(),
            _ => unreachable!(),
        }));
        assert_eq!(response.proposed_effects().unwrap(), original);
    }

    #[test]
    fn accepted_proposal_holds_chosen_model_memory_policy() {
        let response = StructuredResponse::parse(
            r#"{"segments":[{"text":"hi"}],"memory_add":["normal|Кошка любит молоко"]}"#,
        )
        .unwrap();
        let selected = crate::generation::ProposedResponse::from_structured_with_memory_policy(
            response.clone(),
            ModelMemoryAddPolicy::Lexical {
                threshold_per_mille: 800,
            },
        )
        .unwrap();
        assert!(matches!(selected.effects(),
            [ResponseEffect::MutateMemory(commands)]
            if matches!(&commands[0], MemoryCommand::AddLexicallyDeduplicated { threshold_per_mille: 800, .. })));
        let legacy = crate::generation::ProposedResponse::from_structured(response).unwrap();
        assert!(matches!(legacy.effects(),
            [ResponseEffect::MutateMemory(commands)]
            if matches!(&commands[0], MemoryCommand::Add { .. })));
    }

    #[test]
    fn invalid_model_dedup_setting_rejects_complete_proposal_without_partial_effects() {
        let response = StructuredResponse::parse(
            r#"{"segments":[{"text":"hi"}],"attitude_change":1,"memory_add":["high|fact"]}"#,
        )
        .unwrap();
        for invalid in [0, 499, 1001, u16::MAX] {
            let error = response
                .proposed_effects_with_memory_policy(ModelMemoryAddPolicy::Lexical {
                    threshold_per_mille: invalid,
                })
                .unwrap_err();
            assert!(matches!(error, GenerationError::Response(message)
                if message.contains("dedup threshold")));
        }
        assert!(matches!(
            response.proposed_effects().unwrap().as_slice(),
            [
                ResponseEffect::ChangeCharacterState(_),
                ResponseEffect::MutateMemory(_)
            ]
        ));
    }

    #[test]
    fn provider_schema_is_capability_limited() {
        let schema = gemini_message_schema();
        assert_eq!(
            schema["properties"]["segments"]["items"]["properties"]["emotions"]["type"],
            "array"
        );
        assert_eq!(schema["required"], json!(["segments"]));
        assert_eq!(
            schema["properties"]["segments"]["items"]["required"],
            json!(["text"])
        );
        let properties = schema["properties"].as_object().unwrap();
        for field in ["reminder_add", "reminder_delete", "timer_add", "tool_call"] {
            assert!(properties.contains_key(field), "{field} must be reachable");
        }
        assert_eq!(
            properties["tool_call"]["properties"]["args"]["properties"]["action"]["enum"],
            json!(["list", "add", "timer", "delete", "update"])
        );
        assert!(properties.get("entities").is_none());
        assert!(properties.get("relations").is_none());
        let segment = &schema["properties"]["segments"]["items"]["properties"];
        assert_eq!(segment["commands"]["type"], "array");
        assert_eq!(segment["start_game"]["type"], "string");
        assert_eq!(segment["end_game"]["type"], "string");
        assert!(segment.as_object().unwrap().get("animations").is_none());
    }

    #[test]
    fn accepted_segments_never_persist_executable_game_fields() {
        let parsed = StructuredResponse::parse(
            r#"{"segments":[{"text":"your move","start_game":"seabattle","commands":["PlaceShip,D5,4,H"]}]}"#,
        )
        .unwrap();
        let proposal = crate::generation::ProposedResponse::from_structured(parsed).unwrap();
        assert!(proposal.segments()[0].commands.is_empty());
        assert!(proposal.segments()[0].start_game.is_none());
        assert!(matches!(
            proposal.effects(),
            [ResponseEffect::Game(actions)] if actions.len() == 2
        ));
        let unknown =
            StructuredResponse::parse(r#"{"segments":[{"text":"hi","commands":["DeleteSave"]}]}"#)
                .unwrap();
        assert!(crate::generation::ProposedResponse::from_structured(unknown).is_err());
        let foreign_game =
            StructuredResponse::parse(r#"{"segments":[{"text":"hi","start_game":"chess"}]}"#)
                .unwrap();
        assert!(crate::generation::ProposedResponse::from_structured(foreign_game).is_err());
    }
}
