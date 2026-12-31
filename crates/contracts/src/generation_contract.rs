//! Provider-boundary observation contract. Independent of generation, request and persistence owners.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};
use std::net::IpAddr;
use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};
use thiserror::Error;
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProviderKind {
    Gemini,
    OpenAi,
}

#[derive(Debug, Clone, Error, PartialEq, Eq)]
pub enum GenerationError {
    #[error("provider is not registered: {0:?}")]
    Unavailable(ProviderKind),
    #[error("provider is registered twice: {0:?}")]
    Duplicate(ProviderKind),
    #[error("transport error: {0}")]
    Transport(String),
    #[error("LLM request deadline exceeded")]
    DeadlineExceeded,
    #[error("provider returned HTTP {0}")]
    Http(u16),
    #[error("context retrieval failed: {0}")]
    Retrieval(String),
    #[error("invalid provider response: {0}")]
    Response(String),
    #[error("structured response has no spoken segments")]
    EmptySpoken,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptRole {
    System,
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptMessage {
    pub role: PromptRole,
    pub text: Arc<str>,
}

/// Provider-reported token counts. Missing values stay missing; this type is
/// never populated from a local estimate or a previous response.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProviderUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub cached_input_tokens: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct PreparedRequest {
    pub protocol: Arc<str>,
    pub dialect: Arc<str>,
    pub provider: ProviderKind,
    pub model: Arc<str>,
    /// Endpoint without credentials, query or fragment.
    pub endpoint: Arc<str>,
    pub temperature: Option<f32>,
    pub max_output_tokens: Option<u32>,
    /// The provider-neutral prompt used to produce `payload_json`.
    pub prompt: Arc<[PromptMessage]>,
    /// Exact request JSON for text-only requests. Media payloads are redacted
    /// before passing into observers to prevent retaining binary attachments.
    pub payload_json: Arc<str>,
    pub captured_at: SystemTime,
}

#[derive(Debug, Clone)]
pub struct ProviderReply {
    pub status: Option<u16>,
    /// Body received before provider decoding or application validation.
    pub raw_body: Arc<str>,
    /// Provider answer text before application validation, excluding thought parts.
    pub answer_text: Option<Arc<str>>,
    /// False when transport stopped or the bounded response limit was hit.
    pub complete: bool,
    pub finish_reason: Option<Arc<str>>,
    pub usage: Option<ProviderUsage>,
    pub elapsed: Duration,
}

/// Closed diagnostic vocabulary for provider failures known at their source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderFailureDetail {
    Connect,
    ReadBody,
    InvalidHttpJson,
    InvalidStream,
    IncompleteStream,
    ResponseTooLarge,
    InvalidAnswerJson,
    IncompleteAnswerJson,
    InvalidAnswerSchema,
    MissingAnswer,
    IncompleteAnswer,
}

/// Best-effort synchronous observation at the provider boundary. Observer
/// failures are not represented here and cannot change the generation result.
pub trait GenerationObserver: Send {
    fn retry_after(&mut self, _ms: u64) {}
    fn retry_scheduled(&mut self, _status: Option<u16>, _next: usize, _total: u8, _delay_ms: u64) {}
    fn request_prepared(&mut self, _request: PreparedRequest) {}
    fn response_received(&mut self, _response: ProviderReply) {}
    fn failure_detail(&mut self, _detail: ProviderFailureDetail) {}
    fn stream_body_started(&mut self) {}
    fn stream_delta(&mut self, _delta: &str) {}
    fn stream_reset(&mut self) {}
    /// True when a presentation channel took ownership of this opener.
    fn tool_opener(&mut self, _depth: usize, _text: &str) -> bool {
        false
    }
    fn tool_started(
        &mut self,
        _name: &str,
        _args: &serde_json::Map<String, serde_json::Value>,
        _spoken: &str,
    ) {
    }
    fn tool_finished(&mut self) {}
    fn failed(&mut self, _error: &GenerationError) {}
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct PresetId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PresetDeletion {
    pub id: PresetId,
    pub replacement: Option<PresetId>,
    pub catalog_revision: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CharacterSettings {
    pub presets: OperationPresets,
    #[serde(default)]
    pub prompt_set: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PresetSelection {
    #[default]
    Active,
    Specific(PresetId),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperationPresets {
    pub reply: PresetSelection,
    pub react: PresetSelection,
    pub initiate: PresetSelection,
}

/// Selected by the request owner before converting model-proposed memory writes.
/// The manual editor and prompt seeding do not use this policy.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ModelMemoryAddPolicy {
    #[default]
    Ordinary,
    Lexical {
        threshold_per_mille: u16,
    },
}

impl ModelMemoryAddPolicy {
    pub fn validate(self) -> Result<(), GenerationError> {
        if let Self::Lexical {
            threshold_per_mille,
        } = self
            && !(500..=1000).contains(&threshold_per_mille)
        {
            return Err(GenerationError::Response(
                "model memory dedup threshold must be 500..1000 per mille".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillLoadingMode {
    #[default]
    OnDemand,
    Eager,
}

pub const HISTORY_IMAGE_LIMIT: u8 = 4;
pub const DEFAULT_RECENT_IMAGES: u8 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ToolSettings {
    pub enabled: bool,
    pub reminders: bool,
    pub calculator: bool,
    pub memory_search: bool,
    pub load_skill: bool,
    pub skill_loading_mode: SkillLoadingMode,
    pub max_depth: u8,
    pub web: WebToolSettings,
}

impl Default for ToolSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            reminders: true,
            calculator: false,
            memory_search: true,
            load_skill: false,
            skill_loading_mode: SkillLoadingMode::OnDemand,
            max_depth: 2,
            web: WebToolSettings::default(),
        }
    }
}

impl ToolSettings {
    pub fn validate(&self) -> Result<(), GenerationError> {
        if self.max_depth > 5 {
            return Err(GenerationError::Response(
                "tool depth cannot exceed five".into(),
            ));
        }
        self.web.validate()?;
        Ok(())
    }

    pub fn supports(&self, name: &str) -> bool {
        (self.enabled || name == "load_skill")
            && self.max_depth > 0
            && match name {
                "calculator" => self.calculator,
                "memory_search" => self.memory_search,
                "load_skill" => {
                    self.load_skill && self.skill_loading_mode == SkillLoadingMode::OnDemand
                }
                "web_search" => {
                    self.web.enabled
                        && self.web.search_enabled
                        && self.web.search_endpoint.is_some()
                }
                "web_reader" => {
                    self.web.enabled
                        && self.web.reader_enabled
                        && !self.web.reader_allowed_hosts.is_empty()
                }
                _ => false,
            }
    }

    pub fn available_names(&self) -> Vec<&'static str> {
        ["calculator", "memory_search", "web_search", "web_reader"]
            .into_iter()
            .filter(|name| self.supports(name))
            .collect()
    }
}

const MAX_URL: usize = 2048;
const MAX_HOSTS: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct WebToolSettings {
    pub enabled: bool,
    pub search_enabled: bool,
    pub reader_enabled: bool,
    pub search_endpoint: Option<String>,
    pub reader_allowed_hosts: Vec<String>,
}

impl WebToolSettings {
    pub fn validate(&self) -> Result<(), GenerationError> {
        if self.reader_allowed_hosts.len() > MAX_HOSTS {
            return Err(invalid_web_tool("too many reader allowlisted hosts"));
        }
        for host in &self.reader_allowed_hosts {
            if validate_host(host).is_err() || host != &host.to_ascii_lowercase() {
                return Err(invalid_web_tool("invalid reader allowlisted host"));
            }
        }
        if self.enabled && self.search_enabled {
            let endpoint = self
                .search_endpoint
                .as_deref()
                .ok_or_else(|| invalid_web_tool("search endpoint is not configured"))?;
            let url = validate_web_url(endpoint)?;
            if url.query().is_some() {
                return Err(invalid_web_tool(
                    "search endpoint must not have a query string",
                ));
            }
        }
        if self.enabled && self.reader_enabled && self.reader_allowed_hosts.is_empty() {
            return Err(invalid_web_tool(
                "web reader requires an explicit host allowlist",
            ));
        }
        Ok(())
    }
}

pub fn invalid_web_tool(message: &str) -> GenerationError {
    GenerationError::Response(format!("web tool: {message}"))
}

fn validate_host(host: &str) -> Result<(), GenerationError> {
    if host.is_empty()
        || host.len() > 253
        || !host.is_ascii()
        || host.ends_with('.')
        || host.parse::<IpAddr>().is_ok()
        || host.split('.').count() < 2
        || host.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
        || [
            "localhost",
            "local",
            "internal",
            "test",
            "invalid",
            "example",
            "onion",
        ]
        .contains(&host.rsplit('.').next().unwrap_or_default())
    {
        return Err(invalid_web_tool("hostname is not a public DNS name"));
    }
    Ok(())
}

pub fn validate_web_url(input: &str) -> Result<Url, GenerationError> {
    if input.len() > MAX_URL || input.chars().any(char::is_control) {
        return Err(invalid_web_tool("URL exceeds limits"));
    }
    let url = Url::parse(input).map_err(|_| invalid_web_tool("invalid URL"))?;
    if url.scheme() != "https"
        || url.port_or_known_default() != Some(443)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid_web_tool(
            "HTTPS port 443 without credentials or fragment is required",
        ));
    }
    validate_host(
        url.host_str()
            .ok_or_else(|| invalid_web_tool("missing host"))?,
    )?;
    Ok(url)
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SegmentIntent {
    #[serde(rename = "type")]
    pub kind: String,
    pub payload: Map<String, Value>,
}

impl<'de> Deserialize<'de> for SegmentIntent {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct WireIntent {
            #[serde(rename = "type")]
            kind: String,
            #[serde(default = "empty_payload")]
            payload: Value,
        }

        fn empty_payload() -> Value {
            Value::Object(Map::new())
        }

        let WireIntent { kind, payload } = WireIntent::deserialize(deserializer)?;
        let kind = kind.trim();
        let payload = match (kind, payload) {
            (_, Value::Object(fields)) => fields,
            (
                "inventory.take"
                | "inventory.collect"
                | "inventory.drop"
                | "inventory.return"
                | "inventory.equip_right"
                | "inventory.equip_left"
                | "inventory.equip_head"
                | "load_skill",
                value,
            ) => shorthand_payload(kind, value),
            (_, value) => object_or_json_string(value).map_err(serde::de::Error::custom)?,
        };
        Ok(Self {
            kind: kind.to_owned(),
            payload,
        })
    }
}

fn shorthand_payload(kind: &str, payload: Value) -> Map<String, Value> {
    let decoded = match payload {
        Value::String(raw) => match serde_json::from_str::<Value>(&raw) {
            Ok(value) => value,
            // A broken object or array must never become an item name or skill ID.
            Err(_) if raw.trim_start().starts_with(['{', '[']) => return Map::new(),
            // Python's json.loads also recognizes non-finite numeric constants.
            Err(_) if matches!(raw.trim(), "NaN" | "Infinity" | "-Infinity") => return Map::new(),
            Err(_) => Value::String(raw),
        },
        value => value,
    };
    match decoded {
        Value::Object(fields) => fields,
        Value::String(name) if !name.trim().is_empty() => {
            let name = Value::String(name.trim().to_owned());
            if kind == "load_skill" {
                Map::from_iter([("ids".into(), Value::Array(vec![name]))])
            } else {
                Map::from_iter([("object".into(), name)])
            }
        }
        _ => Map::new(),
    }
}

pub fn object_or_json_string<'de, D>(deserializer: D) -> Result<Map<String, Value>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Value::deserialize(deserializer)?;
    match value {
        Value::Object(fields) => Ok(fields),
        Value::String(raw) => {
            serde_json::from_str::<Map<String, Value>>(&raw).map_err(serde::de::Error::custom)
        }
        _ => Err(serde::de::Error::custom(
            "expected JSON object or encoded object",
        )),
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ResponseSegment {
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub emotions: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub animations: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub idle_animations: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub movement_modes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub visual_effects: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clothes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub music: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub interactions: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub face_params: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub intents: Vec<SegmentIntent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_game: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_game: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_sleep: Option<bool>,
}

impl ResponseSegment {
    pub fn spoken(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    pub fn has_unsupported_non_game_content(&self) -> bool {
        !self.animations.is_empty()
            || !self.idle_animations.is_empty()
            || !self.movement_modes.is_empty()
            || !self.visual_effects.is_empty()
            || !self.clothes.is_empty()
            || !self.music.is_empty()
            || !self.interactions.is_empty()
            || !self.face_params.is_empty()
            || !self.intents.is_empty()
            || self.allow_sleep.is_some()
    }

    /// Remove executable game fields before the segment is persisted as a
    /// dialogue message. Placement commands would otherwise disclose a fleet
    /// to anyone who can read the accepted message.
    pub fn sanitized_for_persistence(&self) -> Self {
        let mut segment = self.clone();
        segment.commands.clear();
        segment.start_game = None;
        segment.end_game = None;
        segment.animations.clear();
        segment.idle_animations.clear();
        segment.movement_modes.clear();
        segment.visual_effects.clear();
        segment.clothes.clear();
        segment.music.clear();
        segment.interactions.clear();
        segment.face_params.clear();
        segment.intents.clear();
        segment.allow_sleep = None;
        segment
    }
}

#[cfg(test)]
mod intent_payload_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn inventory_shorthands_round_trip_as_objects() {
        for kind in [
            "inventory.take",
            "inventory.collect",
            "inventory.drop",
            "inventory.return",
            "inventory.equip_right",
            "inventory.equip_left",
            "inventory.equip_head",
        ] {
            for payload in [
                json!(" Cat "),
                json!(r#""Cat""#),
                json!(r#"{"object":"Cat"}"#),
                json!({"object":"Cat"}),
            ] {
                let wire = json!({"payload": payload, "type": format!(" {kind} ")});
                let intent: SegmentIntent = serde_json::from_value(wire).unwrap();
                assert_eq!(
                    serde_json::to_value(intent).unwrap(),
                    json!({"type":kind, "payload":{"object":"Cat"}})
                );
            }
        }
    }

    #[test]
    fn invalid_inventory_payload_is_empty_and_preserves_other_intents() {
        for payload in [
            json!(""),
            json!("  "),
            json!("[]"),
            json!("null"),
            json!("123"),
            json!("true"),
            json!("NaN"),
            json!("-Infinity"),
            json!(r#"  {"object":"#),
            json!(" [broken"),
            json!(null),
            json!(42),
            json!(["Cat"]),
        ] {
            let segment: ResponseSegment = serde_json::from_value(json!({
                "text":"hi",
                "intents":[
                    {"type":"inventory.take","payload":payload},
                    {"type":"inventory.drop","payload":{"object":"Ball","quantity":2}}
                ]
            }))
            .unwrap();
            assert_eq!(segment.intents.len(), 2);
            assert!(segment.intents[0].payload.is_empty());
            assert_eq!(segment.intents[1].payload["object"], "Ball");
            assert_eq!(segment.intents[1].payload["quantity"], 2);
        }
    }

    #[test]
    fn quoted_numeric_names_and_extra_object_fields_are_preserved() {
        let wire = r#"{"text":"hi","intents":[
            {"type":"inventory.take","payload":"\"123\""},
            {"type":"inventory.collect","payload":"{\"object\":\"Cat\",\"count\":2}"}
        ]}"#;
        let segment: ResponseSegment = serde_json::from_str(wire).unwrap();
        assert_eq!(segment.intents[0].payload["object"], "123");
        assert_eq!(
            json!(segment.intents[1].payload),
            json!({"object":"Cat","count":2})
        );
    }

    #[test]
    fn skill_id_is_not_an_inventory_object() {
        for raw in [" wardrobe ", r#""wardrobe""#, r#"{"ids":["wardrobe"]}"#] {
            let intent: SegmentIntent = serde_json::from_value(json!({
                "type":"load_skill", "payload":raw
            }))
            .unwrap();
            assert_eq!(json!(intent.payload), json!({"ids":["wardrobe"]}));
        }
    }

    #[test]
    fn unrelated_intents_and_tool_arguments_still_require_objects() {
        for kind in [
            "inventory.execute",
            "inventory.unequip_head",
            "actor.start_fight",
        ] {
            let wire = json!({"type":kind,"payload":"Cat"});
            assert!(serde_json::from_value::<SegmentIntent>(wire).is_err());
        }
        assert!(object_or_json_string(json!("Cat")).is_err());
        let missing: SegmentIntent = serde_json::from_str(r#"{"type":"actor.sleep"}"#).unwrap();
        assert!(missing.payload.is_empty());
        assert!(
            serde_json::from_str::<SegmentIntent>(r#"{"type":"inventory.take","extra":1}"#)
                .is_err()
        );
    }
}
