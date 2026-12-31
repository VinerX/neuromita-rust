use std::{
    borrow::Cow,
    collections::VecDeque,
    fmt,
    sync::{Arc, Weak},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use super::{
    EffectPhase, ProcessingStage, ProviderRejection, RequestId, RequestMetadata, RequestOutcome,
    RequestSource, RequestState, RequestTransition, TurnIntent,
};
use crate::{
    character::CharacterContext,
    generation::{
        GenerationError, PreparedRequest, PromptRole, ProviderKind, ProviderReply, ProviderUsage,
    },
    identity::{CharacterId, EventId},
};

pub const DIAGNOSTIC_SCHEMA_VERSION: u32 = 1;
const ESTIMATE_METHOD: &str = "local ceil(chars/4); not provider usage";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiagnosticsLimits {
    pub retained_traces: usize,
    pub retained_errors: usize,
    pub retained_expired: usize,
    pub max_text_bytes: usize,
    pub max_body_bytes: usize,
    pub max_messages: usize,
    pub max_transitions: usize,
}

impl Default for DiagnosticsLimits {
    fn default() -> Self {
        Self {
            retained_traces: 64,
            retained_errors: 32,
            retained_expired: 128,
            max_text_bytes: 16 * 1024,
            max_body_bytes: 32 * 1024,
            max_messages: 64,
            max_transitions: 32,
        }
    }
}

impl DiagnosticsLimits {
    pub fn with_retention(mut self, traces: usize, errors: usize) -> Self {
        self.retained_traces = traces.max(1);
        self.retained_errors = errors.max(1);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoundedText {
    pub text: String,
    pub bytes: usize,
    pub truncated: bool,
}

impl BoundedText {
    fn capture(redactor: &mut DiagnosticRedactor, value: &str, limit: usize) -> Self {
        let value = redactor.redacted(value);
        let bytes = value.len();
        let text = truncate_utf8(&value, limit).to_owned();
        Self {
            truncated: text.len() < value.len(),
            text,
            bytes,
        }
    }

    fn bounded(&self, limit: usize) -> Self {
        let text = truncate_utf8(&self.text, limit).to_owned();
        Self {
            truncated: text.len() < self.bytes,
            text,
            bytes: self.bytes,
        }
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }
}

fn truncate_utf8(value: &str, limit: usize) -> &str {
    if value.len() <= limit {
        return value;
    }
    let mut end = limit;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RedactionSummary {
    pub credential_occurrences: usize,
    pub auth_url_occurrences: usize,
    pub policy: String,
}

#[derive(Clone, Default)]
struct DiagnosticRedactor {
    secrets: Vec<String>,
    redactions: RedactionSummary,
}

impl fmt::Debug for DiagnosticRedactor {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DiagnosticRedactor")
            .field("configured_secrets", &self.secrets.len())
            .field("redactions", &self.redactions)
            .finish()
    }
}

impl DiagnosticRedactor {
    fn configure(&mut self, values: impl IntoIterator<Item = String>) {
        for value in values {
            if value.is_empty() {
                continue;
            }
            for variant in [
                value.clone(),
                percent_encode(&value, false),
                percent_encode(&value, true),
                escaped_json_variant(&value),
            ] {
                if !self.secrets.contains(&variant) {
                    self.secrets.push(variant);
                }
            }
        }
        self.secrets
            .sort_by_key(|secret| std::cmp::Reverse(secret.len()));
        self.redactions.policy = "provider credentials, URL userinfo, query and fragment values, encoded credential variants and foreign owners are redacted or hidden".into();
    }

    fn redact(&mut self, value: &str) -> String {
        self.redacted(value).into_owned()
    }

    // Only re-escape matching string tokens. Parsing the whole body as Value
    // would reorder keys, discard duplicates and miss JSON embedded in logs.
    fn expose_json_matches<'a>(&self, value: &'a str) -> Cow<'a, str> {
        if !value.contains(r"\u") && !value.contains(r"\/") {
            return Cow::Borrowed(value);
        }
        let mut out = String::new();
        let mut last = 0;
        let mut start = None;
        let mut escaped = false;
        for (i, byte) in value.bytes().enumerate() {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if matches!(byte, b'\r' | b'\n') {
                start = None;
            } else if byte == b'"' {
                let Some(begin) = start.take() else {
                    start = Some(i);
                    continue;
                };
                let token = &value[begin..=i];
                if !token.contains(r"\u") && !token.contains(r"\/") {
                    continue;
                }
                let Ok(decoded) = serde_json::from_str::<String>(token) else {
                    continue;
                };
                let sensitive = self.secrets.iter().any(|s| decoded.contains(s.as_str()))
                    || (value[i + 1..].trim_start().starts_with([':', '='])
                        && PARAMETER_NAMES
                            .iter()
                            .any(|name| decoded.eq_ignore_ascii_case(name)))
                    || (decoded.contains([':', '='])
                        && (0..decoded.len()).any(|pos| {
                            parameter_at(decoded.as_bytes(), pos, &PARAMETER_NAMES).is_some()
                        }))
                    || (decoded.contains(['?', '#', '@']) && find_scheme(&decoded).is_some());
                if sensitive {
                    out.push_str(&value[last..=begin]);
                    out.push_str(&escaped_json_variant(&decoded));
                    last = i;
                }
            }
        }
        if last == 0 {
            return Cow::Borrowed(value);
        }
        out.push_str(&value[last..]);
        Cow::Owned(out)
    }

    fn redacted<'a>(&mut self, value: &'a str) -> Cow<'a, str> {
        let mut text = self.expose_json_matches(value);
        for secret in &self.secrets {
            let count = text.matches(secret.as_str()).count();
            if count > 0 {
                self.redactions.credential_occurrences += count;
                text = Cow::Owned(text.replace(secret.as_str(), "[REDACTED]"));
            }
        }
        let text = redact_parameters(&mut self.redactions, text);
        redact_urls(&mut self.redactions, text)
    }
}

fn percent_encode(value: &str, form: bool) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(char::from(byte));
        } else if form && byte == b' ' {
            encoded.push('+');
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn escaped_json_variant(value: &str) -> String {
    let encoded = serde_json::to_string(value).unwrap_or_else(|_| format!("\"{value}\""));
    encoded
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
        .unwrap_or(value)
        .to_owned()
}

const PARAMETER_NAMES: [&str; 10] = [
    "x-api-key",
    "authorization",
    "access_token",
    "refresh_token",
    "api_key",
    "api-key",
    "password",
    "secret",
    "token",
    "key",
];

fn redact_parameters<'a>(summary: &mut RedactionSummary, value: Cow<'a, str>) -> Cow<'a, str> {
    let bytes = value.as_bytes();
    let mut output = String::new();
    let mut last = 0;
    let mut cursor = 0;
    while cursor < bytes.len() {
        if let Some((value_start, value_end)) = parameter_at(bytes, cursor, &PARAMETER_NAMES) {
            output.push_str(&value[last..value_start]);
            output.push_str("[REDACTED]");
            summary.credential_occurrences += 1;
            last = value_end;
            cursor = value_end;
            continue;
        }
        cursor += 1;
    }
    if last == 0 {
        return value;
    }
    output.push_str(&value[last..]);
    Cow::Owned(output)
}

fn parameter_at(bytes: &[u8], cursor: usize, names: &[&str]) -> Option<(usize, usize)> {
    let before_ok = cursor == 0
        || bytes[cursor - 1].is_ascii_whitespace()
        || matches!(
            bytes[cursor - 1],
            b'"' | b'\'' | b'{' | b'(' | b'[' | b'&' | b'?' | b',' | b';'
        );
    if !before_ok {
        return None;
    }
    let name = names.iter().find(|name| {
        bytes[cursor..]
            .get(..name.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(name.as_bytes()))
    })?;
    let mut separator = cursor + name.len();
    while separator < bytes.len() && bytes[separator].is_ascii_whitespace() {
        separator += 1;
    }
    if separator < bytes.len() && matches!(bytes[separator], b'"' | b'\'') {
        separator += 1;
        while separator < bytes.len() && bytes[separator].is_ascii_whitespace() {
            separator += 1;
        }
    }
    if separator >= bytes.len() || !matches!(bytes[separator], b'=' | b':') {
        return None;
    }
    let mut value_start = separator + 1;
    while value_start < bytes.len() && bytes[value_start].is_ascii_whitespace() {
        value_start += 1;
    }
    let quote = (value_start < bytes.len() && matches!(bytes[value_start], b'"' | b'\''))
        .then(|| bytes[value_start]);
    if quote.is_some() {
        value_start += 1;
    }
    let mut value_end = value_start;
    match quote {
        Some(quote) => {
            while value_end < bytes.len() {
                match bytes[value_end] {
                    b'\\' => value_end = (value_end + 2).min(bytes.len()),
                    byte if byte == quote => break,
                    b'\n' | b'\r' => break,
                    _ => value_end += 1,
                }
            }
        }
        None if *name == "authorization" || (*name == "x-api-key" && bytes[separator] == b':') => {
            while value_end < bytes.len() && !matches!(bytes[value_end], b'\n' | b'\r' | b'"') {
                value_end += 1;
            }
        }
        None => {
            while value_end < bytes.len()
                && !bytes[value_end].is_ascii_whitespace()
                && !matches!(
                    bytes[value_end],
                    b'"' | b'\'' | b'&' | b',' | b';' | b'}' | b']'
                )
            {
                value_end += 1;
            }
        }
    }
    (value_end > value_start).then_some((value_start, value_end))
}

fn redact_urls<'a>(summary: &mut RedactionSummary, value: Cow<'a, str>) -> Cow<'a, str> {
    let mut output = String::new();
    let mut rest = value.as_ref();
    while let Some((position, scheme_len)) = find_scheme(rest) {
        output.push_str(&rest[..position]);
        let token_source = &rest[position..];
        let end = token_source
            .find(|character: char| {
                character.is_whitespace() || matches!(character, '"' | '\'' | '<' | '>' | ',')
            })
            .unwrap_or(token_source.len());
        let (token, redacted) = sanitize_url(&token_source[..end], scheme_len);
        if redacted {
            summary.auth_url_occurrences += 1;
        }
        output.push_str(&token);
        rest = &token_source[end..];
    }
    if output.is_empty() {
        return value;
    }
    output.push_str(rest);
    Cow::Owned(output)
}

fn find_scheme(value: &str) -> Option<(usize, usize)> {
    let bytes = value.as_bytes();
    value.match_indices(['h', 'H']).find_map(|(index, _)| {
        let rest = &bytes[index..];
        ["http://", "https://", r"http:\/\/", r"https:\/\/"]
            .iter()
            .find(|scheme| {
                rest.get(..scheme.len())
                    .is_some_and(|s| s.eq_ignore_ascii_case(scheme.as_bytes()))
            })
            .map(|scheme| (index, scheme.len()))
    })
}

fn sanitize_url(token: &str, scheme_len: usize) -> (String, bool) {
    let (scheme, rest) = token.split_at(scheme_len);
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(authority_end);
    let mut redacted = false;
    let authority = if let Some((_, host)) = authority.rsplit_once('@') {
        redacted = true;
        format!("[REDACTED]@{host}")
    } else {
        authority.to_owned()
    };
    let tail = if let Some(index) = tail.find(['?', '#']) {
        redacted = true;
        format!("{}[REDACTED]", &tail[..=index])
    } else {
        tail.to_owned()
    };
    (format!("{scheme}{authority}{tail}"), redacted)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosisMetadata {
    pub id: Uuid,
    pub character: CharacterId,
    pub source: RequestSource,
    pub intent: TurnIntent,
}

impl From<&RequestMetadata> for DiagnosisMetadata {
    fn from(metadata: &RequestMetadata) -> Self {
        Self {
            id: metadata.id.0,
            character: metadata.character_id,
            source: metadata.source,
            intent: metadata.intent,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceMark {
    pub name: String,
    pub offset_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TraceTiming {
    pub started_at_unix_ms: u64,
    pub elapsed_ms: u64,
    pub marks: Vec<TraceMark>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DiagnosticState {
    Pending,
    Processing { stage: String },
    Finished { outcome: String },
    Cancelled,
    AcceptedElsewhere { event_id: Uuid },
}

impl From<&RequestState> for DiagnosticState {
    fn from(state: &RequestState) -> Self {
        match state {
            RequestState::Pending => Self::Pending,
            RequestState::Processing(ProcessingStage::GeneratingText) => Self::Processing {
                stage: "generating_text".into(),
            },
            RequestState::Processing(ProcessingStage::TextReady { .. }) => Self::Processing {
                stage: "text_ready".into(),
            },
            RequestState::Processing(ProcessingStage::GeneratingVoice { .. }) => Self::Processing {
                stage: "generating_voice".into(),
            },
            RequestState::Processing(ProcessingStage::Accepting { .. }) => Self::Processing {
                stage: "accepting".into(),
            },
            RequestState::Cancelled => Self::Cancelled,
            RequestState::Finished(outcome) => Self::Finished {
                outcome: outcome_name(outcome).into(),
            },
        }
    }
}

fn outcome_name(outcome: &RequestOutcome) -> &'static str {
    match outcome {
        RequestOutcome::Success(_) => "success",
        RequestOutcome::TextGenerationFailed(_) => "text_generation_failed",
        RequestOutcome::VoiceGenerationFailed { .. } => "voice_generation_failed",
        RequestOutcome::InternalError(_) => "internal_error",
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticTransition {
    pub revision: u64,
    pub phase: EffectPhase,
    pub state: DiagnosticState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureStage {
    Queue,
    PromptPreparation,
    ContextRetrieval,
    ProviderConfiguration,
    ProviderTransport,
    ProviderTimeout,
    ProviderHttp,
    ProviderResponse,
    ProviderResponseMalformed,
    VoiceSynthesis,
    Acceptance,
    Internal,
}

impl FailureStage {
    fn from_generation(error: &GenerationError, malformed: bool) -> Self {
        match error {
            GenerationError::Unavailable(_) | GenerationError::Duplicate(_) => {
                Self::ProviderConfiguration
            }
            GenerationError::Transport(_) => Self::ProviderTransport,
            GenerationError::DeadlineExceeded => Self::ProviderTimeout,
            GenerationError::Http(_) => Self::ProviderHttp,
            GenerationError::Retrieval(_) => Self::ContextRetrieval,
            GenerationError::Response(_) if malformed => Self::ProviderResponseMalformed,
            GenerationError::Response(_) => Self::ProviderResponse,
            GenerationError::EmptySpoken => Self::ProviderResponse,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenEstimatePart {
    pub index: usize,
    pub role: String,
    pub chars: usize,
    pub estimated_tokens: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TokenEstimate {
    pub method: String,
    pub input_chars: usize,
    pub output_chars: usize,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    pub per_message: Vec<TokenEstimatePart>,
}

impl TokenEstimate {
    fn tokens(chars: usize) -> u64 {
        (chars as u64).div_ceil(4)
    }

    fn set_input(
        &mut self,
        parts: impl IntoIterator<Item = (String, usize)>,
        leading: usize,
        first_retained: usize,
    ) {
        self.method = ESTIMATE_METHOD.into();
        self.per_message.clear();
        self.input_chars = 0;
        for (index, (role, chars)) in parts.into_iter().enumerate() {
            self.input_chars += chars;
            if index < leading || index >= first_retained {
                self.per_message.push(TokenEstimatePart {
                    index,
                    role,
                    chars,
                    estimated_tokens: Self::tokens(chars),
                });
            }
        }
        self.input_tokens = Self::tokens(self.input_chars);
        self.recalculate();
    }

    fn set_output(&mut self, chars: usize) {
        self.method = ESTIMATE_METHOD.into();
        self.output_chars = chars;
        self.output_tokens = Self::tokens(chars);
        self.recalculate();
    }

    fn recalculate(&mut self) {
        self.total_tokens = self.input_tokens.saturating_add(self.output_tokens);
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActualUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub cached_input_tokens: Option<u64>,
}

impl From<&ProviderUsage> for ActualUsage {
    fn from(usage: &ProviderUsage) -> Self {
        Self {
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            total_tokens: usage.total_tokens,
            cached_input_tokens: usage.cached_input_tokens,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UsageTrace {
    pub estimated: TokenEstimate,
    pub actual: Option<ActualUsage>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromptMessageTrace {
    pub index: usize,
    pub role: String,
    pub text: BoundedText,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PromptTrace {
    pub system_instruction: Option<BoundedText>,
    pub messages: Vec<PromptMessageTrace>,
    pub messages_truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HardcoreIdentity {
    pub actor_instance_id: BoundedText,
    pub epoch: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextSummary {
    pub branch_id: Uuid,
    pub through: u64,
    pub history_events: usize,
    pub memories: usize,
    pub memory_islands: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history_selection: Option<crate::knowledge::history_selection::HistorySelection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history_route: Option<crate::knowledge::history_selection::HistoryRoute>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_budget: Option<crate::knowledge::memory_context::MemoryBudget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<crate::timeline::domain::ActorKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hardcore: Option<HardcoreIdentity>,
    pub accepted_replies: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderRequestTrace {
    pub provider: String,
    pub protocol: String,
    pub dialect: String,
    pub model: BoundedText,
    pub endpoint: BoundedText,
    pub temperature: Option<f32>,
    pub max_output_tokens: Option<u32>,
    pub body: BoundedText,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderResponseTrace {
    pub status: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejection: Option<ProviderRejection>,
    pub raw_body: BoundedText,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer_text: Option<BoundedText>,
    pub complete: bool,
    pub finish_reason: Option<BoundedText>,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DiagnosticOutcome {
    Success {
        event_id: Uuid,
    },
    Cancelled,
    AcceptedElsewhere {
        event_id: Uuid,
    },
    Failed {
        stage: FailureStage,
        message: BoundedText,
        malformed: bool,
        partial_text: Option<BoundedText>,
    },
    PartialError {
        stage: FailureStage,
        message: BoundedText,
        accepted_text: BoundedText,
    },
}

impl DiagnosticOutcome {
    pub fn is_error(&self) -> bool {
        matches!(self, Self::Failed { .. } | Self::PartialError { .. })
    }
}

#[derive(Clone, Default)]
struct ArchiveArtifacts {
    prompt: Option<Arc<PromptTrace>>,
    provider_request: Option<Arc<ProviderRequestTrace>>,
    provider_response: Option<Arc<ProviderResponseTrace>>,
    estimates: Option<Arc<Vec<TokenEstimatePart>>>,
}

impl fmt::Debug for ArchiveArtifacts {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ArchiveArtifacts")
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone)]
pub struct RequestTrace {
    // Live authorization only. These fields are not part of the archived DiagnosticView.
    pub(crate) admission: Option<crate::timeline::selection::TimelineAdmission>,
    final_http_failure: Option<u16>,
    http_failures: u8,
    pub metadata: RequestMetadata,
    pub guidance: Arc<str>,
    pub preset_description: String,
    pub context: Option<ContextSummary>,
    pub generated_text: Option<Arc<str>>,
    pub transitions: Vec<RequestTransition>,
    pub schema_version: u32,
    pub input: BoundedText,
    pub context_summary: Option<ContextSummary>,
    pub prompt: Option<PromptTrace>,
    pub provider_request: Option<ProviderRequestTrace>,
    pub provider_response: Option<ProviderResponseTrace>,
    pub provider_error: Option<BoundedText>,
    pub usage: UsageTrace,
    pub outcome: Option<DiagnosticOutcome>,
    pub timing: TraceTiming,
    pub redaction: RedactionSummary,
    pub complete: bool,
    started: Instant,
    prompt_started: Option<Instant>,
    provider_started: Option<Instant>,
    limits: DiagnosticsLimits,
    redactor: DiagnosticRedactor,
    archive: Option<ArchiveArtifacts>,
}

impl RequestTrace {
    pub(crate) fn new(
        metadata: RequestMetadata,
        guidance: &str,
        limits: DiagnosticsLimits,
    ) -> Self {
        let started = Instant::now();
        let mut redactor = DiagnosticRedactor::default();
        redactor.configure([]);
        let input = BoundedText::capture(&mut redactor, guidance, limits.max_text_bytes);
        let guidance = Arc::from(input.text.clone());
        Self {
            admission: None,
            final_http_failure: None,
            http_failures: 0,
            metadata,
            guidance,
            preset_description: String::new(),
            context: None,
            generated_text: None,
            transitions: vec![RequestTransition {
                revision: 0,
                phase: EffectPhase::Working,
                state: DiagnosticState::Pending,
            }],
            schema_version: DIAGNOSTIC_SCHEMA_VERSION,
            input,
            context_summary: None,
            prompt: None,
            provider_request: None,
            provider_response: None,
            provider_error: None,
            usage: UsageTrace::default(),
            outcome: None,
            timing: TraceTiming {
                started_at_unix_ms: unix_ms(),
                elapsed_ms: 0,
                marks: vec![TraceMark {
                    name: "enqueued".into(),
                    offset_ms: 0,
                }],
            },
            redaction: redactor.redactions.clone(),
            complete: false,
            started,
            prompt_started: None,
            provider_started: None,
            limits,
            redactor,
            archive: None,
        }
    }

    pub(crate) fn enable_archive_capture(&mut self) {
        self.archive = Some(ArchiveArtifacts::default());
    }

    /// Take the full redacted provider artifacts before the bounded trace enters
    /// the in-memory retention store.
    pub(crate) fn take_archive_view(&mut self, accepted: bool) -> Option<DiagnosticView> {
        let archive = self.archive.take()?;
        if !accepted {
            return None;
        }
        let mut view = self.view();
        if let Some(prompt) = archive.prompt {
            view.prompt = Some(Arc::unwrap_or_clone(prompt));
        }
        if let Some(request) = archive.provider_request {
            view.provider_request = Some(Arc::unwrap_or_clone(request));
        }
        if let Some(response) = archive.provider_response {
            view.provider_response = Some(Arc::unwrap_or_clone(response));
        }
        if let Some(estimates) = archive.estimates {
            view.usage.estimated.per_message = Arc::unwrap_or_clone(estimates);
        }
        Some(view)
    }

    pub(crate) fn configure_redaction(&mut self, secrets: impl IntoIterator<Item = String>) {
        self.redactor.configure(secrets);
        let guidance = self.redactor.redact(&self.guidance);
        self.guidance = Arc::from(truncate_utf8(&guidance, self.limits.max_text_bytes));
        let preset = std::mem::take(&mut self.preset_description);
        self.set_preset_description(preset);
        let mut input = BoundedText::capture(
            &mut self.redactor,
            &self.input.text,
            self.limits.max_text_bytes,
        );
        if self.input.truncated {
            input.truncated = true;
            input.bytes = input
                .bytes
                .saturating_add(self.input.bytes.saturating_sub(self.input.text.len()));
        }
        self.input = input;
        self.redaction = self.redactor.redactions.clone();
    }

    pub(crate) fn set_preset_description(&mut self, description: String) {
        self.preset_description = self.redactor.redact(&description);
        self.preset_description =
            truncate_utf8(&self.preset_description, self.limits.max_text_bytes).to_owned();
        self.redaction = self.redactor.redactions.clone();
    }

    fn mark(&mut self, name: &str) {
        let offset_ms = self.started.elapsed().as_millis() as u64;
        self.timing.elapsed_ms = offset_ms;
        self.timing.marks.push(TraceMark {
            name: name.into(),
            offset_ms,
        });
    }

    pub(crate) fn mark_started(&mut self) {
        self.mark("started");
        self.prompt_started = Some(Instant::now());
    }

    pub(crate) fn prepared(&mut self, context: &CharacterContext) {
        self.mark("prepared");
        self.context_summary = Some(ContextSummary {
            branch_id: context.anchor.branch_id,
            through: context.anchor.through,
            history_events: context.view.context_entry_count(),
            memories: context.memories.len(),
            memory_islands: context.memory_islands.len(),
            history_selection: None,
            history_route: None,
            memory_budget: None,
            owner: Some(context.actor_key()),
            hardcore: context
                .runtime_context
                .as_ref()
                .and_then(|runtime| runtime.hardcore_scope.as_ref())
                .map(|scope| HardcoreIdentity {
                    actor_instance_id: BoundedText::capture(
                        &mut self.redactor,
                        &scope.actor_instance_id,
                        self.limits.max_text_bytes,
                    ),
                    epoch: scope.epoch,
                }),
            accepted_replies: context.state.accepted_replies,
        });
        let current = context.current_input.as_ref();
        let ingress = if current.is_empty() {
            ingress_text(context).unwrap_or_default()
        } else {
            current
        };
        if !ingress.is_empty() {
            self.input =
                BoundedText::capture(&mut self.redactor, ingress, self.limits.max_text_bytes);
        }
        self.context = self.context_summary.clone();
        self.redaction = self.redactor.redactions.clone();
    }

    pub(crate) fn provider_requested(&mut self, request: PreparedRequest) {
        self.mark("provider_request");
        self.provider_started = Some(Instant::now());
        let archive = self.archive.is_some();
        let limit = if archive {
            super::archive::PROMPT_BYTES
        } else {
            self.limits.max_text_bytes
        };
        let body_limit = if archive {
            super::archive::BODY_BYTES
        } else {
            self.limits.max_body_bytes
        };
        let messages_limit = if archive {
            super::archive::MESSAGE_COUNT
        } else {
            self.limits.max_messages
        };
        // Preserve the first leading system instruction separately for the existing viewer.
        // Any later system instructions remain in the ordered message list.
        let leading_system = request
            .prompt
            .first()
            .is_some_and(|message| message.role == PromptRole::System);
        let leading = usize::from(leading_system);
        let ordered = &request.prompt[leading..];
        let mut remaining = super::archive::PROMPT_BYTES;
        let mut prompt = PromptTrace::default();
        // Keep the current task and its context when the history exceeds either limit.
        for (index, message) in ordered.iter().enumerate().rev().take(messages_limit) {
            if archive && remaining == 0 {
                break;
            }
            let text = BoundedText::capture(
                &mut self.redactor,
                &message.text,
                if archive { remaining } else { limit },
            );
            remaining = remaining.saturating_sub(text.bytes);
            prompt.messages.push(PromptMessageTrace {
                index,
                role: prompt_role_name(message.role).into(),
                text,
            });
        }
        prompt.messages.reverse();
        prompt.messages_truncated = prompt.messages.len() < ordered.len();
        if leading_system {
            prompt.system_instruction = Some(BoundedText::capture(
                &mut self.redactor,
                &request.prompt[0].text,
                if archive { remaining } else { limit },
            ));
        }
        self.usage.estimated.set_input(
            request.prompt.iter().map(|message| {
                (
                    prompt_role_name(message.role).to_owned(),
                    message.text.chars().count(),
                )
            }),
            leading,
            request.prompt.len() - prompt.messages.len(),
        );
        let provider_request = ProviderRequestTrace {
            provider: provider_name(request.provider),
            protocol: BoundedText::capture(
                &mut self.redactor,
                &request.protocol,
                self.limits.max_text_bytes,
            )
            .text,
            dialect: BoundedText::capture(
                &mut self.redactor,
                &request.dialect,
                self.limits.max_text_bytes,
            )
            .text,
            model: BoundedText::capture(
                &mut self.redactor,
                &request.model,
                self.limits.max_text_bytes,
            ),
            endpoint: BoundedText::capture(
                &mut self.redactor,
                &request.endpoint,
                self.limits.max_text_bytes,
            ),
            temperature: request.temperature,
            max_output_tokens: request.max_output_tokens,
            body: BoundedText::capture(&mut self.redactor, &request.payload_json, body_limit),
        };
        if let Some(archive) = &mut self.archive {
            self.prompt = Some(PromptTrace {
                system_instruction: prompt
                    .system_instruction
                    .as_ref()
                    .map(|text| text.bounded(self.limits.max_text_bytes)),
                messages: prompt
                    .messages
                    .iter()
                    .skip(
                        prompt
                            .messages
                            .len()
                            .saturating_sub(self.limits.max_messages),
                    )
                    .map(|message| PromptMessageTrace {
                        index: message.index,
                        role: message.role.clone(),
                        text: message.text.bounded(self.limits.max_text_bytes),
                    })
                    .collect(),
                messages_truncated: prompt.messages_truncated
                    || prompt.messages.len() > self.limits.max_messages,
            });
            self.provider_request = Some(ProviderRequestTrace {
                provider: provider_request.provider.clone(),
                protocol: provider_request.protocol.clone(),
                dialect: provider_request.dialect.clone(),
                model: provider_request.model.clone(),
                endpoint: provider_request.endpoint.clone(),
                temperature: provider_request.temperature,
                max_output_tokens: provider_request.max_output_tokens,
                body: provider_request.body.bounded(self.limits.max_body_bytes),
            });
            archive.prompt = Some(Arc::new(prompt));
            archive.provider_request = Some(Arc::new(provider_request));
            archive.estimates = Some(Arc::new(self.usage.estimated.per_message.clone()));
            let first = request
                .prompt
                .len()
                .saturating_sub(self.limits.max_messages);
            self.usage
                .estimated
                .per_message
                .retain(|part| part.index < leading || part.index >= first);
        } else {
            self.prompt = Some(prompt);
            self.provider_request = Some(provider_request);
        }
        self.redaction = self.redactor.redactions.clone();
    }

    pub(crate) fn provider_replied(&mut self, reply: ProviderReply) {
        // A log row has no attempt ordinal. Never substitute a later HTTP error for it.
        if matches!(reply.status, Some(400..=599)) {
            self.http_failures = self.http_failures.saturating_add(1);
        }
        let rejection = ProviderRejection::from_response(reply.status, &reply.raw_body);
        self.mark("provider_response");
        let limit = self.limits.max_text_bytes;
        let response = ProviderResponseTrace {
            status: reply.status,
            rejection,
            raw_body: BoundedText::capture(
                &mut self.redactor,
                &reply.raw_body,
                if self.archive.is_some() {
                    super::archive::BODY_BYTES
                } else {
                    self.limits.max_body_bytes
                },
            ),
            answer_text: reply.answer_text.as_ref().map(|answer| {
                BoundedText::capture(
                    &mut self.redactor,
                    answer,
                    if self.archive.is_some() {
                        super::archive::BODY_BYTES
                    } else {
                        limit
                    },
                )
            }),
            complete: reply.complete,
            finish_reason: reply
                .finish_reason
                .as_ref()
                .map(|reason| BoundedText::capture(&mut self.redactor, reason, limit)),
            elapsed_ms: reply.elapsed.as_millis() as u64,
        };
        self.provider_response = Some(if let Some(archive) = &mut self.archive {
            let bounded = ProviderResponseTrace {
                status: response.status,
                rejection,
                raw_body: response.raw_body.bounded(self.limits.max_body_bytes),
                answer_text: response
                    .answer_text
                    .as_ref()
                    .map(|answer| answer.bounded(limit)),
                complete: response.complete,
                finish_reason: response.finish_reason.clone(),
                elapsed_ms: response.elapsed_ms,
            };
            archive.provider_response = Some(Arc::new(response));
            bounded
        } else {
            response
        });
        self.usage.actual = reply.usage.as_ref().map(ActualUsage::from);
        self.redaction = self.redactor.redactions.clone();
        if let Some(response) = &self.provider_response
            && let Some(status) = response
                .status
                .filter(|status| !(200..300).contains(status))
        {
            tracing::warn!(
                target: "neuromita::diagnostics::provider",
                request_id = %self.metadata.id,
                status,
                elapsed_ms = response.elapsed_ms,
                complete = response.complete,
                rejection_category = rejection.map(|r| tracing::field::display(r.category.as_str())),
                rejection_field = rejection.and_then(|r| r.field).map(|field| tracing::field::display(field.as_str())),
                rejection_code = rejection.and_then(|r| r.code).map(|code| tracing::field::display(code.as_str())),
                "provider returned unsuccessful HTTP status"
            );
        }
    }

    pub(crate) fn provider_failed(&mut self, error: &GenerationError) {
        self.mark("provider_failed");
        self.provider_error = Some(BoundedText::capture(
            &mut self.redactor,
            &error.to_string(),
            self.limits.max_text_bytes,
        ));
        self.redaction = self.redactor.redactions.clone();
    }

    pub(crate) fn text_ready(&mut self, text: &str) {
        self.mark("text_ready");
        self.usage.estimated.set_output(text.chars().count());
        let text = BoundedText::capture(&mut self.redactor, text, self.limits.max_text_bytes);
        self.generated_text = Some(Arc::from(text.text));
        self.redaction = self.redactor.redactions.clone();
    }

    pub(crate) fn voice_started(&mut self) {
        self.mark("voice_started");
    }

    pub(crate) fn voice_finished(&mut self) {
        self.mark("voice_finished");
    }

    pub(crate) fn accepting(&mut self) {
        self.mark("accepting");
    }

    pub(crate) fn outcome(&mut self, outcome: &RequestOutcome) {
        self.final_http_failure = match outcome {
            RequestOutcome::TextGenerationFailed(GenerationError::Http(code)) => Some(*code),
            _ => None,
        };
        let malformed = self.provider_response.is_some()
            && matches!(
                outcome,
                RequestOutcome::TextGenerationFailed(GenerationError::Response(_))
            );
        if let RequestOutcome::TextGenerationFailed(error) = outcome {
            let reply = self.provider_response.as_ref();
            let status = match error {
                GenerationError::Http(code) => Some(*code),
                GenerationError::Response(_) | GenerationError::EmptySpoken => {
                    reply.and_then(|r| r.status)
                }
                _ => None,
            };
            let reply = reply.filter(|r| status.is_some() && r.status == status);
            let rejection = reply
                .and_then(|r| r.rejection)
                .or_else(|| ProviderRejection::for_failure(status, error));
            let finish_reason =
                reply
                    .and_then(|r| r.finish_reason.as_ref())
                    .map(|r| match r.text.as_str() {
                        reason @ ("stop" | "STOP" | "length" | "MAX_TOKENS" | "SAFETY"
                        | "content_filter" | "RECITATION" | "completed"
                        | "tool_calls") => reason,
                        _ => "other",
                    });
            tracing::warn!(target: "neuromita::diagnostics::generation",
                request_id = %self.metadata.id.0, stage = ?FailureStage::from_generation(error, malformed),
                http_status = status, finish_reason, complete = reply.map(|r| r.complete),
                rejection_category = rejection.map(|r| tracing::field::display(r.category.as_str())),
                rejection_field = rejection.and_then(|r| r.field).map(|field| tracing::field::display(field.as_str())),
                rejection_code = rejection.and_then(|r| r.code).map(|code| tracing::field::display(code.as_str())),
                "text generation failed");
            if let Some(reason) = rejection
                && let Some(response) = self.provider_response.as_mut()
                && response.status == status
                && response.rejection.is_none()
            {
                response.rejection = Some(reason);
                if let Some(copy) = self
                    .archive
                    .as_mut()
                    .and_then(|a| a.provider_response.as_mut())
                {
                    Arc::make_mut(copy).rejection = Some(reason);
                }
            }
        }
        self.outcome = Some(match outcome {
            RequestOutcome::Success(response) => DiagnosticOutcome::Success {
                event_id: response.event_id.0,
            },
            RequestOutcome::TextGenerationFailed(error) => DiagnosticOutcome::Failed {
                stage: FailureStage::from_generation(error, malformed),
                message: BoundedText::capture(
                    &mut self.redactor,
                    &error.to_string(),
                    self.limits.max_text_bytes,
                ),
                malformed,
                partial_text: self.generated_text.as_ref().map(|text| {
                    BoundedText::capture(&mut self.redactor, text, self.limits.max_text_bytes)
                }),
            },
            RequestOutcome::VoiceGenerationFailed { response, error } => {
                DiagnosticOutcome::PartialError {
                    stage: FailureStage::VoiceSynthesis,
                    message: BoundedText::capture(
                        &mut self.redactor,
                        &error.to_string(),
                        self.limits.max_text_bytes,
                    ),
                    accepted_text: BoundedText::capture(
                        &mut self.redactor,
                        &response.text,
                        self.limits.max_text_bytes,
                    ),
                }
            }
            RequestOutcome::InternalError(error) => DiagnosticOutcome::Failed {
                stage: FailureStage::Internal,
                message: BoundedText::capture(
                    &mut self.redactor,
                    &error.message,
                    self.limits.max_text_bytes,
                ),
                malformed: false,
                partial_text: error.partial_text.as_ref().map(|text| {
                    BoundedText::capture(&mut self.redactor, text, self.limits.max_text_bytes)
                }),
            },
        });
        self.redaction = self.redactor.redactions.clone();
    }

    pub(crate) fn accepted_elsewhere(&mut self, event: EventId, revision: u64) {
        self.outcome = Some(DiagnosticOutcome::AcceptedElsewhere { event_id: event.0 });
        self.transitions.push(RequestTransition {
            revision,
            phase: EffectPhase::Applied,
            state: DiagnosticState::AcceptedElsewhere { event_id: event.0 },
        });
        if self.transitions.len() > self.limits.max_transitions {
            self.transitions.remove(1.min(self.transitions.len() - 1));
        }
        self.redaction = self.redactor.redactions.clone();
    }

    pub(crate) fn cancelled(&mut self) {
        self.outcome = Some(DiagnosticOutcome::Cancelled);
        self.redaction = self.redactor.redactions.clone();
    }

    pub(crate) fn finished(&mut self) {
        self.redactor.secrets.clear();
        self.mark("finished");
        self.timing.elapsed_ms = self.started.elapsed().as_millis() as u64;
        self.complete = true;
    }

    pub(crate) fn push_transition(
        &mut self,
        revision: u64,
        phase: EffectPhase,
        state: &RequestState,
    ) {
        self.transitions.push(RequestTransition {
            revision,
            phase,
            state: DiagnosticState::from(state),
        });
        let limit = self.limits.max_transitions;
        if self.transitions.len() > limit {
            self.transitions.remove(1.min(self.transitions.len() - 1));
        }
    }

    pub(crate) fn belongs_to_turn(&self, turn: crate::timeline::selection::TimelineTurn) -> bool {
        self.metadata.character_id == turn.character
            && self.admission.is_some_and(|admission| {
                admission.selection == turn.selection
                    && admission.context_epoch == turn.context_epoch
            })
            && self.context_summary.as_ref().is_some_and(|context| {
                context.owner == Some(turn.owner)
                    && context.branch_id == turn.selection.branch_id.0
                    && (turn.context_epoch..=turn.context_head).contains(&context.through)
            })
    }

    pub(crate) fn matches_http_failure(&self, id: RequestId, status: u16) -> bool {
        !id.0.is_nil()
            && self.metadata.id == id
            && self.complete
            && (400..=599).contains(&status)
            && self.http_failures == 1
            && self.final_http_failure == Some(status)
            && matches!(
                &self.outcome,
                Some(DiagnosticOutcome::Failed {
                    stage: FailureStage::ProviderHttp,
                    ..
                })
            )
            && self.provider_response.as_ref().and_then(|r| r.status) == Some(status)
    }

    pub fn error_summary(&self) -> Option<DiagnosticErrorSummary> {
        let (stage, message, malformed, partial_text) = match self.outcome.as_ref()? {
            DiagnosticOutcome::Failed {
                stage,
                message,
                malformed,
                partial_text,
            } => (*stage, message.clone(), *malformed, partial_text.clone()),
            DiagnosticOutcome::PartialError {
                stage,
                message,
                accepted_text,
            } => (*stage, message.clone(), false, Some(accepted_text.clone())),
            DiagnosticOutcome::Success { .. }
            | DiagnosticOutcome::AcceptedElsewhere { .. }
            | DiagnosticOutcome::Cancelled => return None,
        };
        Some(DiagnosticErrorSummary {
            request_id: self.metadata.id.0,
            character: self.metadata.character_id,
            source: self.metadata.source,
            stage,
            malformed,
            message,
            partial_text,
            at_unix_ms: self.timing.started_at_unix_ms,
        })
    }

    pub fn summary(&self) -> RequestTraceSummary {
        RequestTraceSummary {
            request_id: self.metadata.id.0,
            character: self.metadata.character_id,
            source: self.metadata.source,
            intent: self.metadata.intent,
            complete: self.complete,
            outcome: self.outcome.as_ref().map(|outcome| match outcome {
                DiagnosticOutcome::Success { .. } => "success",
                DiagnosticOutcome::AcceptedElsewhere { .. } => "accepted_elsewhere",
                DiagnosticOutcome::Cancelled => "cancelled",
                DiagnosticOutcome::Failed { .. } => "failed",
                DiagnosticOutcome::PartialError { .. } => "partial_error",
            }),
            started_at_unix_ms: self.timing.started_at_unix_ms,
            elapsed_ms: self.timing.elapsed_ms,
        }
    }

    pub(crate) fn journal_failure_view(
        &self,
        id: RequestId,
        status: u16,
        fence: super::TimelineFence,
    ) -> Option<DiagnosticView> {
        if !self.matches_http_failure(id, status) {
            return None;
        }
        let source = match self.metadata.source {
            RequestSource::Presenter => RequestSource::Presenter,
            RequestSource::Game(session) if !session.is_nil() => RequestSource::Game(Uuid::nil()),
            _ => return None,
        };
        let intent = match self.metadata.intent {
            TurnIntent::Reply(_) => TurnIntent::Reply(EventId(Uuid::nil())),
            TurnIntent::React(_) => TurnIntent::React(EventId(Uuid::nil())),
            TurnIntent::Initiate => TurnIntent::Initiate,
        };
        let response = self.provider_response.as_ref()?;
        Some(
            JournalFailure {
                fence,
                id,
                character: self.metadata.character_id,
                source,
                intent,
                status,
                response_complete: response.complete,
                rejection: response.rejection,
            }
            .project(),
        )
    }

    pub fn view(&self) -> DiagnosticView {
        DiagnosticView {
            journal_failure: None,
            archive_copy: None,
            schema_version: self.schema_version,
            request: DiagnosisMetadata::from(&self.metadata),
            input: self.input.clone(),
            preset_description: self.preset_description.clone(),
            context: self.context_summary.clone(),
            prompt: self.prompt.clone(),
            provider_request: self.provider_request.clone(),
            provider_response: self.provider_response.clone(),
            provider_error: self.provider_error.clone(),
            usage: self.usage.clone(),
            outcome: self.outcome.clone(),
            transitions: self
                .transitions
                .iter()
                .map(|transition| DiagnosticTransition {
                    revision: transition.revision,
                    phase: transition.phase,
                    state: transition.state.clone(),
                })
                .collect(),
            timing: self.timing.clone(),
            redaction: self.redaction.clone(),
            complete: self.complete,
            missing: self.missing_artifacts(),
        }
    }

    fn missing_artifacts(&self) -> Vec<String> {
        let mut missing = Vec::new();
        if self.prompt.is_none() {
            missing.push(match self.outcome.as_ref() {
                Some(DiagnosticOutcome::Cancelled) => {
                    "prompt: not prepared before cancellation".into()
                }
                _ => "prompt: provider was not invoked".into(),
            });
        }
        if self.provider_request.is_none() {
            missing.push("provider_request: not sent".into());
        }
        if self.provider_response.is_none() {
            missing.push(match self.outcome.as_ref() {
                Some(DiagnosticOutcome::Cancelled) => {
                    "provider_response: cancelled before a body arrived".into()
                }
                Some(DiagnosticOutcome::Failed {
                    stage: FailureStage::ProviderTransport,
                    ..
                }) => "provider_response: transport failed".into(),
                _ => "provider_response: no body received".into(),
            });
        }
        if self.usage.actual.is_none() {
            missing.push("actual_usage: provider did not report usage".into());
        }
        if self
            .provider_response
            .as_ref()
            .is_some_and(|response| !response.complete)
        {
            missing.push("provider_response: incomplete body (partial prefix retained)".into());
        }
        missing
    }

    pub fn error_history_entry(&self) -> Option<DiagnosticErrorSummary> {
        self.error_summary()
    }

    pub fn section_json(&self, section: DiagnosticSection) -> Result<String, serde_json::Error> {
        let view = self.view();
        let value = serde_json::to_value(&view)?;
        let selected = match section {
            DiagnosticSection::All => value,
            DiagnosticSection::Ingress => serde_json::json!({
                "request": view.request,
                "input": view.input,
                "preset": view.preset_description,
            }),
            DiagnosticSection::Prompt => serde_json::json!({
                "context": view.context,
                "prompt": view.prompt,
            }),
            DiagnosticSection::Request => serde_json::json!({
                "provider_request": view.provider_request,
            }),
            DiagnosticSection::Response => serde_json::json!({
                "provider_response": view.provider_response,
                "provider_error": view.provider_error,
            }),
            DiagnosticSection::Usage => serde_json::json!({
                "usage": view.usage,
            }),
            DiagnosticSection::Error => serde_json::json!({
                "outcome": view.outcome,
                "missing": view.missing,
                "redaction": view.redaction,
            }),
            DiagnosticSection::Lifecycle => serde_json::json!({
                "timing": view.timing,
                "transitions": view.transitions,
                "complete": view.complete,
            }),
        };
        serde_json::to_string_pretty(&selected)
    }

    pub fn to_json_pretty(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(&self.view())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticView {
    #[serde(skip)]
    journal_failure: Option<Box<JournalFailure>>,
    #[serde(skip)]
    pub archive_copy: Option<super::ArchiveCopy>,
    pub schema_version: u32,
    pub request: DiagnosisMetadata,
    pub input: BoundedText,
    pub preset_description: String,
    pub context: Option<ContextSummary>,
    pub prompt: Option<PromptTrace>,
    pub provider_request: Option<ProviderRequestTrace>,
    pub provider_response: Option<ProviderResponseTrace>,
    pub provider_error: Option<BoundedText>,
    pub usage: UsageTrace,
    pub outcome: Option<DiagnosticOutcome>,
    pub transitions: Vec<DiagnosticTransition>,
    pub timing: TraceTiming,
    pub redaction: RedactionSummary,
    pub complete: bool,
    pub missing: Vec<String>,
}

// This in-process receipt cannot be restored from an archive or clipboard JSON.
#[derive(Debug, Clone, Copy)]
struct JournalFailure {
    fence: super::TimelineFence,
    id: RequestId,
    character: CharacterId,
    source: RequestSource,
    intent: TurnIntent,
    status: u16,
    response_complete: bool,
    rejection: Option<ProviderRejection>,
}

impl JournalFailure {
    fn project(self) -> DiagnosticView {
        let empty = BoundedText {
            text: String::new(),
            bytes: 0,
            truncated: false,
        };
        let mut text = format!("HTTP {}", self.status);
        if let Some(reason) = self.rejection {
            text.push_str(" category=");
            text.push_str(reason.category.as_str());
            if let Some(field) = reason.field {
                text.push_str(" field=");
                text.push_str(field.as_str());
            }
            if let Some(code) = reason.code {
                text.push_str(" code=");
                text.push_str(code.as_str());
            }
        }
        DiagnosticView {
            journal_failure: Some(Box::new(self)),
            archive_copy: None,
            schema_version: DIAGNOSTIC_SCHEMA_VERSION,
            request: DiagnosisMetadata {
                id: self.id.0,
                character: self.character,
                source: self.source,
                intent: self.intent,
            },
            input: empty.clone(),
            preset_description: String::new(),
            context: None,
            prompt: None,
            provider_request: None,
            provider_response: Some(ProviderResponseTrace {
                status: Some(self.status),
                rejection: self.rejection,
                raw_body: empty,
                answer_text: None,
                complete: self.response_complete,
                finish_reason: None,
                elapsed_ms: 0,
            }),
            provider_error: None,
            usage: UsageTrace::default(),
            outcome: Some(DiagnosticOutcome::Failed {
                stage: FailureStage::ProviderHttp,
                message: BoundedText {
                    bytes: text.len(),
                    text,
                    truncated: false,
                },
                malformed: false,
                partial_text: None,
            }),
            transitions: Vec::new(),
            timing: TraceTiming::default(),
            redaction: RedactionSummary::default(),
            complete: true,
            missing: Vec::new(),
        }
    }
}

impl DiagnosticView {
    /// Rebuild from closed labels only, even if a public field changed while queued.
    pub fn checked_journal_failure(
        &self,
        character: CharacterId,
        id: RequestId,
        status: u16,
        fence: super::TimelineFence,
    ) -> Option<Self> {
        let allowed = *self.journal_failure.as_deref()?;
        let response = self.provider_response.as_ref()?;
        if allowed.fence != fence
            || allowed.character != character
            || allowed.id != id
            || allowed.status != status
            || self.request.id != id.0
            || self.request.character != character
            || self.request.source != allowed.source
            || self.request.intent != allowed.intent
            || response.status != Some(status)
            || response.complete != allowed.response_complete
            || response.rejection != allowed.rejection
            || !self.complete
            || self.archive_copy.is_some()
            || !matches!(
                &self.outcome,
                Some(DiagnosticOutcome::Failed {
                    stage: FailureStage::ProviderHttp,
                    ..
                })
            )
        {
            return None;
        }
        Some(allowed.project())
    }
}

fn prompt_role_name(role: PromptRole) -> &'static str {
    match role {
        PromptRole::System => "system",
        PromptRole::User => "user",
        PromptRole::Assistant => "assistant",
    }
}

fn provider_name(kind: ProviderKind) -> String {
    match kind {
        ProviderKind::Gemini => "gemini".into(),
        ProviderKind::OpenAi => "openai".into(),
    }
}

fn ingress_text(context: &CharacterContext) -> Option<&str> {
    let event_id = match context.focus.intent {
        TurnIntent::Reply(id) | TurnIntent::React(id) => id,
        TurnIntent::Initiate => return None,
    };
    context
        .view
        .message_by_event(event_id)
        .map(|event| event.content.as_str())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosticSection {
    All,
    Ingress,
    Prompt,
    Request,
    Response,
    Usage,
    Error,
    Lifecycle,
}

impl DiagnosticSection {
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "all" => Self::All,
            "ingress" => Self::Ingress,
            "prompt" => Self::Prompt,
            "request" => Self::Request,
            "response" => Self::Response,
            "usage" => Self::Usage,
            "error" => Self::Error,
            "lifecycle" => Self::Lifecycle,
            _ => return None,
        })
    }
}

impl fmt::Display for DiagnosticSection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::All => "all",
            Self::Ingress => "ingress",
            Self::Prompt => "prompt",
            Self::Request => "request",
            Self::Response => "response",
            Self::Usage => "usage",
            Self::Error => "error",
            Self::Lifecycle => "lifecycle",
        })
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DiagnosticErrorSummary {
    pub request_id: Uuid,
    pub character: CharacterId,
    pub source: RequestSource,
    pub stage: FailureStage,
    pub malformed: bool,
    pub message: BoundedText,
    pub partial_text: Option<BoundedText>,
    pub at_unix_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct RequestTraceSummary {
    pub request_id: Uuid,
    pub character: CharacterId,
    pub source: RequestSource,
    pub intent: TurnIntent,
    pub complete: bool,
    pub outcome: Option<&'static str>,
    pub started_at_unix_ms: u64,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticSelection {
    Exact,
    Latest,
}

#[derive(Debug, Clone)]
pub struct DiagnosticRecord {
    pub trace: Arc<RequestTrace>,
    pub selection: DiagnosticSelection,
}

impl DiagnosticRecord {
    pub fn export(&self, section: DiagnosticSection) -> Result<String, serde_json::Error> {
        self.trace.section_json(section)
    }

    pub fn copy_text(&self, section: DiagnosticSection) -> Result<String, serde_json::Error> {
        self.export(section)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiagnosticScope {
    character: CharacterId,
    source: Option<RequestSource>,
}

impl DiagnosticScope {
    pub fn character(character: CharacterId) -> Self {
        Self {
            character,
            source: None,
        }
    }

    pub fn owner(character: CharacterId, source: RequestSource) -> Self {
        Self {
            character,
            source: Some(source),
        }
    }

    pub fn character_id(&self) -> CharacterId {
        self.character
    }

    pub fn source(&self) -> Option<RequestSource> {
        self.source
    }

    pub(crate) fn allows(&self, character: CharacterId, source: RequestSource) -> bool {
        character == self.character && self.source.is_none_or(|allowed| allowed == source)
    }
}

#[derive(Debug, Clone, Error, PartialEq, Eq)]
pub enum DiagnosticLookupError {
    #[error("diagnostics are unavailable")]
    Unavailable,
    #[error("diagnostic trace {0} was not found")]
    NotFound(Uuid),
    #[error("diagnostic trace {0} expired from the bounded retention window")]
    Expired(Uuid),
    #[error("diagnostic trace {0} belongs to another owner")]
    OwnershipDenied(Uuid),
    #[error("no diagnostic trace matches this scope")]
    Empty,
    #[error("diagnostics are stopped")]
    Stopped,
}

pub(crate) struct DiagnosticsStore {
    traces: VecDeque<Arc<RequestTrace>>,
    errors: VecDeque<DiagnosticErrorSummary>,
    expired: VecDeque<ExpiredTrace>,
    limits: DiagnosticsLimits,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ExpiredTrace {
    pub id: RequestId,
    pub character: CharacterId,
    pub source: RequestSource,
}

impl DiagnosticsStore {
    pub(crate) fn new(limits: DiagnosticsLimits) -> Self {
        Self {
            traces: VecDeque::new(),
            errors: VecDeque::new(),
            expired: VecDeque::new(),
            limits,
        }
    }

    pub(crate) fn limits(&self) -> DiagnosticsLimits {
        self.limits
    }

    pub(crate) fn complete(&mut self, trace: Arc<RequestTrace>) {
        if let Some(error) = trace.error_history_entry() {
            self.errors.push_back(error);
            while self.errors.len() > self.limits.retained_errors.max(1) {
                self.errors.pop_front();
            }
        }
        self.traces.push_back(trace);
        while self.traces.len() > self.limits.retained_traces.max(1) {
            if let Some(evicted) = self.traces.pop_front() {
                self.expired.push_back(ExpiredTrace {
                    id: evicted.metadata.id,
                    character: evicted.metadata.character_id,
                    source: evicted.metadata.source,
                });
                while self.expired.len() > self.limits.retained_expired.max(1) {
                    self.expired.pop_front();
                }
            }
        }
    }

    pub(crate) fn find(&self, id: RequestId) -> DiagnosticsLookup {
        if let Some(trace) = self.traces.iter().find(|trace| trace.metadata.id == id) {
            return DiagnosticsLookup::Trace(Arc::clone(trace));
        }
        if let Some(expired) = self.expired.iter().find(|trace| trace.id == id) {
            return DiagnosticsLookup::Expired {
                character: expired.character,
                source: expired.source,
            };
        }
        DiagnosticsLookup::Missing
    }

    pub(crate) fn latest(&self, scope: DiagnosticScope) -> Option<Arc<RequestTrace>> {
        self.traces
            .iter()
            .rev()
            .find(|trace| scope.allows(trace.metadata.character_id, trace.metadata.source))
            .cloned()
    }

    pub(crate) fn recent(&self, scope: DiagnosticScope, limit: usize) -> Vec<RequestTraceSummary> {
        self.traces
            .iter()
            .rev()
            .filter(|trace| scope.allows(trace.metadata.character_id, trace.metadata.source))
            .take(limit.max(1))
            .map(|trace| trace.summary())
            .collect()
    }

    pub(crate) fn errors(
        &self,
        scope: DiagnosticScope,
        limit: usize,
    ) -> Vec<DiagnosticErrorSummary> {
        self.errors
            .iter()
            .rev()
            .filter(|error| scope.allows(error.character, error.source))
            .take(limit.max(1))
            .cloned()
            .collect()
    }
}

pub(crate) enum DiagnosticsLookup {
    Trace(Arc<RequestTrace>),
    Expired {
        character: CharacterId,
        source: RequestSource,
    },
    Missing,
}

#[derive(Clone)]
pub struct DiagnosticsAccess {
    inner: Weak<super::registry::RegistryInner>,
    scope: DiagnosticScope,
}

impl DiagnosticsAccess {
    pub(crate) fn new(inner: Weak<super::registry::RegistryInner>, scope: DiagnosticScope) -> Self {
        Self { inner, scope }
    }

    pub fn scope(&self) -> DiagnosticScope {
        self.scope
    }

    pub fn limits(&self) -> Result<DiagnosticsLimits, DiagnosticLookupError> {
        self.inner
            .upgrade()
            .map(|inner| inner.diagnostics_limits())
            .ok_or(DiagnosticLookupError::Unavailable)
    }

    pub fn request(&self, id: RequestId) -> Result<DiagnosticRecord, DiagnosticLookupError> {
        let inner = self
            .inner
            .upgrade()
            .ok_or(DiagnosticLookupError::Unavailable)?;
        match inner.diagnostic(id) {
            DiagnosticsLookup::Trace(trace) => {
                if !self
                    .scope
                    .allows(trace.metadata.character_id, trace.metadata.source)
                {
                    return Err(DiagnosticLookupError::OwnershipDenied(id.0));
                }
                Ok(DiagnosticRecord {
                    trace,
                    selection: DiagnosticSelection::Exact,
                })
            }
            DiagnosticsLookup::Expired { character, source } => {
                if !self.scope.allows(character, source) {
                    return Err(DiagnosticLookupError::OwnershipDenied(id.0));
                }
                Err(DiagnosticLookupError::Expired(id.0))
            }
            DiagnosticsLookup::Missing => Err(DiagnosticLookupError::NotFound(id.0)),
        }
    }

    pub fn latest(&self) -> Result<DiagnosticRecord, DiagnosticLookupError> {
        let inner = self
            .inner
            .upgrade()
            .ok_or(DiagnosticLookupError::Unavailable)?;
        if let Some(trace) = inner.diagnostic_latest(self.scope) {
            return Ok(DiagnosticRecord {
                trace,
                selection: DiagnosticSelection::Latest,
            });
        }
        Err(DiagnosticLookupError::Empty)
    }

    pub fn recent(&self, limit: usize) -> Result<Vec<RequestTraceSummary>, DiagnosticLookupError> {
        self.inner
            .upgrade()
            .map(|inner| inner.diagnostic_recent(self.scope, limit))
            .ok_or(DiagnosticLookupError::Unavailable)
    }

    pub fn errors(
        &self,
        limit: usize,
    ) -> Result<Vec<DiagnosticErrorSummary>, DiagnosticLookupError> {
        self.inner
            .upgrade()
            .map(|inner| inner.diagnostic_errors(self.scope, limit))
            .ok_or(DiagnosticLookupError::Unavailable)
    }
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metadata(character: CharacterId) -> RequestMetadata {
        RequestMetadata {
            id: RequestId::new(),
            character_id: character,
            source: RequestSource::Presenter,
            intent: TurnIntent::Initiate,
        }
    }

    #[test]
    fn provider_rejection_preserves_private_redacted_details_and_safe_labels() {
        let mut trace = RequestTrace::new(
            metadata(CharacterId::Crazy),
            "",
            DiagnosticsLimits {
                max_body_bytes: 8,
                ..Default::default()
            },
        );
        trace.configure_redaction(["sk-fixture".to_owned()]);
        trace.enable_archive_capture();
        trace.provider_replied(ProviderReply {
            status: Some(400),
            raw_body: r#"{"error":{"message":"Parameter out of range sk-fixture","param":"temperature","code":"unsupported_value","value":12345}}"#.into(),
            answer_text: None,
            finish_reason: None,
            complete: true, usage: None, elapsed: Default::default(),
        });
        let live = trace.provider_response.as_ref().unwrap();
        let detailed = trace
            .archive
            .as_ref()
            .unwrap()
            .provider_response
            .as_deref()
            .unwrap();
        assert!(live.raw_body.truncated);
        assert!(detailed.raw_body.text.contains("Parameter out of range"));
        for response in [live, detailed] {
            let rejection = response.rejection.unwrap();
            assert_eq!(rejection.field.unwrap().as_str(), "temperature");
            assert_eq!(rejection.code.unwrap().as_str(), "unsupported_value");
            assert_eq!(rejection.category.as_str(), "invalid_parameter");
            assert!(!response.raw_body.text.contains("sk-fixture"));
            let labels = serde_json::to_string(&rejection).unwrap();
            assert!(!labels.contains("12345") && !labels.contains("sk-fixture"));
        }
        let mut old = serde_json::to_value(live).unwrap();
        old.as_object_mut().unwrap().remove("rejection");
        assert!(
            serde_json::from_value::<ProviderResponseTrace>(old)
                .unwrap()
                .rejection
                .is_none()
        );
    }

    #[test]
    fn json_diagnostics_hide_credentials_before_pretty_print_and_truncation() {
        let mut redactor = DiagnosticRedactor::default();
        redactor.configure(["FIXTUREONLY".to_owned()]);
        for (body, expected, is_url) in [
            (
                r#"{"error":{"message":"FIXTUREONLY"}}"#,
                r#"{"error":{"message":"[REDACTED]"}}"#,
                false,
            ),
            (
                r#"{"Authorization":"Bearer DUMMYMARK"}"#,
                r#"{"Authorization":"[REDACTED]"}"#,
                false,
            ),
            (
                r#"{"error":{"message":"FIXTURE\u004fNLY"}}"#,
                r#"{"error":{"message":"[REDACTED]"}}"#,
                false,
            ),
            (
                r#"{"X-API-Key":"DUMMYMARK"}"#,
                r#"{"X-API-Key":"[REDACTED]"}"#,
                false,
            ),
            (
                r#"{"error":"https://example.invalid/?p=DUMMYMARK"}"#,
                r#"{"error":"https://example.invalid/?[REDACTED]"}"#,
                true,
            ),
            (
                r#"{"error":"https:\/\/example.invalid/?p=DUMMYMARK"}"#,
                r#"{"error":"https://example.invalid/?[REDACTED]"}"#,
                true,
            ),
        ] {
            let before = redactor.redactions.clone();
            let captured = BoundedText::capture(&mut redactor, body, usize::MAX);
            assert_eq!(captured.as_str(), expected);
            assert_eq!(captured.bytes, expected.len());
            assert!(!captured.truncated);
            let parsed: serde_json::Value = serde_json::from_str(captured.as_str()).unwrap();
            let pretty = serde_json::to_string_pretty(&parsed).unwrap();
            assert!(!pretty.contains("FIXTUREONLY") && !pretty.contains("DUMMYMARK"));
            assert_eq!(
                redactor.redactions.auth_url_occurrences - before.auth_url_occurrences,
                usize::from(is_url)
            );
            assert_eq!(
                redactor.redactions.credential_occurrences - before.credential_occurrences,
                usize::from(!is_url)
            );
        }
        let bounded = BoundedText::capture(&mut redactor, r#""FIXTURE\u004fNLY""#, 5);
        assert!(bounded.truncated);
        assert_eq!(bounded.text, "\"[RED");
        assert_eq!(bounded.bytes, r#""[REDACTED]""#.len());
    }

    #[test]
    fn escaped_credentials_preserve_unrelated_log_tokens_and_duplicate_keys() {
        let mut redactor = DiagnosticRedactor::default();
        redactor.configure(["A🚀/B".to_owned()]);
        let safe = r#"prefix { "msg": "\u0410\/b", "msg": "\\u0041", "keynote": "keep" }"#;
        assert!(matches!(redactor.redacted(safe), Cow::Borrowed(_)));
        let input = format!(
            r#"{safe} {{"msg":"A\uD83D\uDE80\/B","msg":"keep","x-API-\u004bey" : "two words"}}"#
        );
        assert_eq!(
            redactor.redact(&input),
            format!(r#"{safe} {{"msg":"[REDACTED]","msg":"keep","x-API-Key" : "[REDACTED]"}}"#)
        );
        assert_eq!(redactor.redactions.credential_occurrences, 2);
        assert_eq!(
            redactor.redact("X-aPi-KeY: two words\r\nNext: ok"),
            "X-aPi-KeY: [REDACTED]\r\nNext: ok"
        );
        assert_eq!(
            redactor.redact("X-API-Key=DUMMYMARK&keep=ok"),
            "X-API-Key=[REDACTED]&keep=ok"
        );
        assert_eq!(
            redactor.redact(r#"{"url":"https:\u002f\/example.invalid/path\u003fp=DUMMYMARK"}"#),
            r#"{"url":"https://example.invalid/path?[REDACTED]"}"#
        );
        assert_eq!(
            redactor.redact(r"GET https:\/\/user:pass@example.invalid/path#DUMMYMARK"),
            r"GET https:\/\/[REDACTED]@example.invalid/path#[REDACTED]"
        );
    }

    #[test]
    fn credentials_encoded_in_urls_and_parameters_are_redacted() {
        let mut redactor = DiagnosticRedactor::default();
        redactor.configure(["s3cr+et&key".to_owned()]);
        let text = "https://user:pass@example.test/v1?key=s3cr%2Bet%26key&x=1#frag key=s3cr%2Bet%26key s3cr+et&key";
        let redacted = redactor.redact(text);
        assert!(!redacted.contains("s3cr+et&key"));
        assert!(!redacted.contains("s3cr%2Bet%26key"));
        assert!(!redacted.contains("user:pass"));
        assert!(!redacted.contains("x=1"), "{redacted}");
        assert!(redacted.contains("[REDACTED]"));
        assert!(redactor.redactions.credential_occurrences > 0);
        assert!(redactor.redactions.auth_url_occurrences > 0);
    }

    #[test]
    fn mixed_parameter_order_and_fragments_are_redacted_left_to_right() {
        let mut redactor = DiagnosticRedactor::default();
        let text = "token=alpha api_key=bravo key=charlie https://host/#secret-fragment";
        let redacted = redactor.redact(text);
        for secret in ["alpha", "bravo", "charlie", "secret-fragment"] {
            assert!(!redacted.contains(secret), "{redacted}");
        }
        assert_eq!(redacted.matches("[REDACTED]").count(), 4);
        assert!(redactor.redactions.credential_occurrences >= 3);
        assert!(redactor.redactions.auth_url_occurrences >= 1);
    }

    #[test]
    fn parameter_scan_is_linear_for_large_bodies() {
        let mut redactor = DiagnosticRedactor::default();
        let mut body = "token=first ".to_owned();
        body.push_str(&"ordinary text ".repeat(32_000));
        body.push_str("api_key=last");
        let redacted = redactor.redact(&body);
        assert!(!redacted.contains("first"));
        assert!(!redacted.contains("last"));
        assert_eq!(redactor.redactions.credential_occurrences, 2);
    }

    #[test]
    fn spaced_json_keys_and_url_fragments_with_queries_are_redacted() {
        let mut redactor = DiagnosticRedactor::default();
        let text = concat!(
            "{\"PassWord\" \t: \"скрыто\", \"ACCESS_TOKEN\"\n: \"opaque\"} ",
            "HtTpS://name:pass@example.test/page#private?query=hidden"
        );
        let result = redactor.redact(text);
        for secret in ["скрыто", "opaque", "name:pass", "private", "hidden"] {
            assert!(!result.contains(secret));
        }
        assert_eq!(redactor.redactions.credential_occurrences, 2);
        assert_eq!(redactor.redactions.auth_url_occurrences, 1);
        assert!(result.ends_with("example.test/page#[REDACTED]"));
    }

    #[test]
    fn large_inline_attachment_is_borrowed_until_bounded_capture() {
        let mut redactor = DiagnosticRedactor::default();
        redactor.configure(["fixture-credential".to_owned()]);
        let body = format!(
            r#"{{"image_url":"data:image/png;base64,{}"}}"#,
            "AQID".repeat(600_000)
        );
        assert!(matches!(redactor.redacted(&body), Cow::Borrowed(_)));
        let captured =
            BoundedText::capture(&mut redactor, &body, super::super::archive::BODY_BYTES);
        assert!(captured.truncated);
        assert_eq!(captured.bytes, body.len());
        assert_eq!(captured.text.len(), super::super::archive::BODY_BYTES);
    }

    #[test]
    fn late_redaction_preserves_ingress_limits_and_drops_secrets_at_finish() {
        let mut trace = RequestTrace::new(
            metadata(CharacterId::Crazy),
            "abc abc abc abc",
            DiagnosticsLimits {
                max_text_bytes: 8,
                ..Default::default()
            },
        );
        trace.set_preset_description("abc abc abc".into());
        trace.configure_redaction(["abc".to_owned()]);
        assert!(trace.input.truncated);
        assert!(trace.input.bytes > trace.input.text.len());
        assert!(trace.guidance.len() <= 8 && trace.preset_description.len() <= 8);
        assert!(!trace.redactor.secrets.is_empty());
        trace.finished();
        assert!(trace.redactor.secrets.is_empty());
        assert!(trace.redaction.credential_occurrences > 0);

        let mut truncated = RequestTrace::new(
            metadata(CharacterId::Crazy),
            "longer than eight",
            DiagnosticsLimits {
                max_text_bytes: 8,
                ..Default::default()
            },
        );
        truncated.configure_redaction(["unrelated".to_owned()]);
        assert!(truncated.input.truncated);
        assert_eq!(truncated.input.bytes, "longer than eight".len());
    }

    #[test]
    fn late_redaction_configuration_rewrites_ingress_and_preset() {
        let mut trace = RequestTrace::new(
            metadata(CharacterId::Crazy),
            "raw s3cr3t value",
            DiagnosticsLimits::default(),
        );
        trace.set_preset_description("preset raw s3cr3t value".into());
        assert!(trace.guidance.contains("s3cr3t"));
        trace.configure_redaction(["s3cr3t".to_owned()]);
        assert!(!trace.guidance.contains("s3cr3t"));
        assert!(!trace.input.text.contains("s3cr3t"));
        assert!(!trace.preset_description.contains("s3cr3t"));
    }

    #[test]
    fn text_limits_apply_to_ingress_output_and_preset_description() {
        let limits = DiagnosticsLimits {
            max_text_bytes: 8,
            ..DiagnosticsLimits::default()
        };
        let mut trace = RequestTrace::new(
            metadata(CharacterId::Crazy),
            "x".repeat(100).as_str(),
            limits,
        );
        trace.set_preset_description("p".repeat(100));
        trace.text_ready(&"y".repeat(100));
        assert!(trace.input.truncated);
        assert!(trace.guidance.len() <= 8);
        assert!(trace.preset_description.len() <= 8);
        assert!(trace.generated_text.as_ref().unwrap().len() <= 8);
    }

    #[test]
    fn quoted_spaced_bearer_and_escaped_credentials_are_fully_redacted() {
        let mut redactor = DiagnosticRedactor::default();
        redactor.configure(["s3cr\"et".to_owned()]);
        let text = concat!(
            "Authorization: Bearer unknown-token\n",
            "{\"password\":\"two words\"} ",
            "{\"password\":\"pa\\\"ss word\"} ",
            "body s3cr\\\"et"
        );
        let redacted = redactor.redact(text);
        for secret in ["unknown-token", "two", "words", "ss word", "s3cr"] {
            assert!(!redacted.contains(secret), "{secret} leaked: {redacted}");
        }
        assert!(redactor.redactions.credential_occurrences >= 3);
    }

    #[test]
    fn estimated_context_sums_the_full_prompt_even_when_trace_messages_are_bounded() {
        let limits = DiagnosticsLimits {
            max_messages: 1,
            max_text_bytes: 8,
            ..DiagnosticsLimits::default()
        };
        let mut trace = RequestTrace::new(metadata(CharacterId::Kind), "input", limits);
        let prompt = [PromptRole::System, PromptRole::User, PromptRole::Assistant].map(|role| {
            crate::generation::PromptMessage {
                role,
                text: Arc::from("a".repeat(100)),
            }
        });
        trace.provider_requested(PreparedRequest {
            protocol: "google".into(),
            dialect: "gemini".into(),
            provider: ProviderKind::Gemini,
            model: "fixture".into(),
            endpoint: "https://example.test".into(),
            temperature: None,
            max_output_tokens: None,
            prompt: Vec::from(prompt).into(),
            payload_json: "{}".into(),
            captured_at: SystemTime::now(),
        });
        assert_eq!(trace.usage.estimated.input_chars, 300);
        assert_eq!(trace.usage.estimated.input_tokens, 75);
        assert_eq!(trace.usage.estimated.per_message.len(), 2);
        let snapshot = trace.prompt.as_ref().unwrap();
        assert!(snapshot.messages_truncated);
        assert_eq!(snapshot.messages[0].index, 1);
        assert_eq!(snapshot.messages[0].role, "assistant");
        assert_eq!(trace.usage.estimated.per_message[0].index, 0);
        assert_eq!(trace.usage.estimated.per_message[1].index, 2);
    }

    #[test]
    fn trace_debug_never_contains_configured_credentials() {
        let mut trace = RequestTrace::new(
            metadata(CharacterId::Crazy),
            "ingress",
            DiagnosticsLimits::default(),
        );
        trace.configure_redaction(["debug-secret-value".to_owned()]);
        assert!(!format!("{trace:?}").contains("debug-secret-value"));
        assert!(format!("{trace:?}").contains("configured_secrets"));
    }

    #[test]
    fn successful_transitions_are_summaries_without_text_or_audio() {
        use crate::{
            character::{AcceptedResponse, CharacterState},
            identity::EventId,
            timeline::ContextAnchor,
            voice::{AudioArtifact, AudioFormat},
        };

        let mut trace = RequestTrace::new(
            metadata(CharacterId::Crazy),
            "ingress",
            DiagnosticsLimits::default(),
        );
        trace.configure_redaction(["credential-value".to_owned()]);
        trace.text_ready("credential-value response");
        let audio_bytes: Arc<[u8]> = vec![91u8; 16].into();
        let response = AcceptedResponse {
            game_invite: None,
            player_access: None,
            text: Arc::from("credential-value response"),
            segments: Vec::new().into(),
            effects: Vec::new().into(),
            state_after: CharacterState {
                accepted_replies: 1,
                revision: 1,
                attitude: 60.0,
                boredom: 10.0,
                stress: 5.0,
            },
            event_id: EventId::new(),
            context: ContextAnchor {
                branch_id: Uuid::new_v4(),
                through: 1,
            },
            audio: Some(AudioArtifact {
                format: AudioFormat::Wave,
                bytes: Arc::clone(&audio_bytes),
            }),
        };
        trace.push_transition(
            1,
            EffectPhase::Applied,
            &RequestState::Finished(RequestOutcome::Success(response)),
        );
        assert_eq!(
            trace.transitions.last().unwrap().state,
            DiagnosticState::Finished {
                outcome: "success".into()
            }
        );
        let debug = format!("{trace:?}");
        assert!(!debug.contains("credential-value"));
        assert_eq!(Arc::strong_count(&audio_bytes), 1);
        assert!(trace.transitions.len() <= trace.limits.max_transitions);
    }

    #[test]
    fn missing_artifacts_are_explicit_after_cancellation() {
        let mut trace = RequestTrace::new(
            metadata(CharacterId::Crazy),
            "hello",
            DiagnosticsLimits::default(),
        );
        trace.mark_started();
        trace.cancelled();
        trace.finished();
        let view = trace.view();
        assert!(view.prompt.is_none());
        assert!(
            view.missing
                .iter()
                .any(|entry| entry.starts_with("provider_request"))
        );
        assert!(view.missing.iter().any(|entry| entry.contains("cancelled")));
    }

    #[test]
    fn drill_requires_live_admission_and_same_instance_even_for_same_character() {
        use crate::identity::{ActorId, BranchId, SessionId};
        use crate::timeline::{
            domain::ActorKey,
            selection::{TimelineAdmission, TimelineSelection, TimelineTurn},
        };
        let mut trace = RequestTrace::new(
            metadata(CharacterId::Crazy),
            "",
            DiagnosticsLimits::default(),
        );
        let mut turn = TimelineTurn {
            character: CharacterId::Crazy,
            owner: ActorKey::new(SessionId::new(), ActorId::new()),
            selection: TimelineSelection {
                branch_id: BranchId::new(),
                generation: 1,
            },
            context_epoch: 2,
            context_head: 5,
            trigger: None,
        };
        trace.admission = Some(TimelineAdmission {
            selection: turn.selection,
            context_epoch: 2,
        });
        assert!(!trace.belongs_to_turn(turn));
        trace.context_summary = Some(ContextSummary {
            branch_id: turn.selection.branch_id.0,
            through: 4,
            history_events: 0,
            memories: 0,
            memory_islands: 0,
            history_selection: None,
            history_route: None,
            memory_budget: None,
            owner: Some(turn.owner),
            hardcore: None,
            accepted_replies: 0,
        });
        assert!(trace.belongs_to_turn(turn));
        let original = turn;
        turn.owner.actor = ActorId::new();
        assert!(!trace.belongs_to_turn(turn));
        turn = original;
        turn.owner.session = SessionId::new();
        assert!(!trace.belongs_to_turn(turn));
        turn = original;
        turn.selection.generation += 1;
        assert!(!trace.belongs_to_turn(turn));
        turn = original;
        turn.selection.branch_id = BranchId::new();
        assert!(!trace.belongs_to_turn(turn));
        assert!(!trace.belongs_to_turn(TimelineTurn {
            context_head: 3,
            ..original
        }));
        assert!(!trace.belongs_to_turn(TimelineTurn {
            context_epoch: 3,
            ..original
        }));
        trace.admission = None;
        assert!(!trace.belongs_to_turn(original));
    }

    #[test]
    fn journal_failure_excludes_untrusted_fields_and_never_accepts_a_full_view() {
        use crate::timeline::{
            ContextAnchor, TimelineFence, domain::BranchId, selection::TimelineSelection,
        };
        let branch = BranchId::new();
        let fence = TimelineFence {
            selection: TimelineSelection {
                branch_id: branch,
                generation: 3,
            },
            at: ContextAnchor {
                branch_id: branch.0,
                through: 7,
            },
        };
        let session = Uuid::new_v4();
        let event = EventId(Uuid::new_v4());
        let mut meta = metadata(CharacterId::Crazy);
        meta.source = RequestSource::Game(session);
        meta.intent = TurnIntent::Reply(event);
        let id = meta.id;
        let mut trace = RequestTrace::new(meta, "PRIVATE_INGRESS", DiagnosticsLimits::default());
        let private = BoundedText {
            text: "PRIVATE_TEXT".into(),
            bytes: 12,
            truncated: false,
        };
        trace.preset_description = "PRIVATE_PRESET".into();
        trace.prompt = Some(PromptTrace {
            system_instruction: Some(private.clone()),
            ..Default::default()
        });
        trace.provider_request = Some(ProviderRequestTrace {
            provider: "PRIVATE_PROVIDER".into(),
            protocol: "PRIVATE_PROTOCOL".into(),
            dialect: "PRIVATE_DIALECT".into(),
            model: private.clone(),
            endpoint: private.clone(),
            temperature: None,
            max_output_tokens: None,
            body: private.clone(),
        });
        trace.context_summary = Some(ContextSummary {
            branch_id: branch.0,
            through: 7,
            history_events: 8,
            memories: 5,
            memory_islands: 1,
            history_selection: None,
            history_route: None,
            memory_budget: None,
            owner: None,
            hardcore: Some(HardcoreIdentity {
                actor_instance_id: private.clone(),
                epoch: 2,
            }),
            accepted_replies: 3,
        });
        trace.provider_error = Some(private.clone());
        trace.generated_text = Some("PRIVATE_PARTIAL".into());
        trace.enable_archive_capture();
        trace.provider_replied(ProviderReply {
            status: Some(400),
            raw_body: r#"{"error":{"message":"PRIVATE_BODY","param":"temperature","code":"unsupported_value"}}"#.into(),
            answer_text: Some("PRIVATE_ANSWER".into()), complete: false,
            finish_reason: Some("PRIVATE_FINISH".into()), usage: None,
            elapsed: std::time::Duration::from_secs(2),
        });
        trace.outcome(&RequestOutcome::TextGenerationFailed(
            GenerationError::Http(400),
        ));
        assert!(trace.journal_failure_view(id, 400, fence).is_none());
        trace.finished();
        assert!(
            trace
                .journal_failure_view(RequestId::new(), 400, fence)
                .is_none()
        );
        assert!(trace.journal_failure_view(id, 403, fence).is_none());
        let check =
            |v: &DiagnosticView| v.checked_journal_failure(CharacterId::Crazy, id, 400, fence);
        assert!(check(&trace.view()).is_none());
        let mut view = trace.journal_failure_view(id, 400, fence).unwrap();
        let json = serde_json::to_string(&view).unwrap();
        for forbidden in [
            "PRIVATE_",
            &session.to_string(),
            &event.0.to_string(),
            &branch.0.to_string(),
        ] {
            assert!(!json.contains(forbidden));
        }
        assert!(json.contains("temperature") && json.contains("unsupported_value"));
        assert!(view.prompt.is_none() && view.context.is_none() && view.provider_request.is_none());
        assert!(view.archive_copy.is_none() && view.provider_error.is_none());
        let response = view.provider_response.as_ref().unwrap();
        assert!(
            response.raw_body.text.is_empty()
                && response.answer_text.is_none()
                && response.finish_reason.is_none()
        );
        assert_eq!(response.status, Some(400));
        assert!(!response.complete);
        assert!(check(&serde_json::from_str::<DiagnosticView>(&json).unwrap()).is_none());
        assert!(
            view.checked_journal_failure(CharacterId::Kind, id, 400, fence)
                .is_none()
        );
        assert!(
            view.checked_journal_failure(CharacterId::Crazy, RequestId::new(), 400, fence)
                .is_none()
        );
        assert!(
            view.checked_journal_failure(CharacterId::Crazy, id, 403, fence)
                .is_none()
        );
        let mut other = fence;
        other.selection.generation += 1;
        assert!(
            view.checked_journal_failure(CharacterId::Crazy, id, 400, other)
                .is_none()
        );
        view.provider_response.as_mut().unwrap().raw_body = private;
        view.prompt = trace.prompt.clone();
        let checked = check(&view).unwrap();
        assert_eq!(serde_json::to_string(&checked).unwrap(), json);
        view.request.id = Uuid::new_v4();
        assert!(check(&view).is_none());
        view.request.id = id.0;
        view.provider_response.as_mut().unwrap().status = Some(401);
        assert!(check(&view).is_none());
        view.provider_response.as_mut().unwrap().status = Some(400);
        let mut relabeled = view.clone();
        relabeled.provider_response.as_mut().unwrap().rejection = None;
        assert!(check(&relabeled).is_none());
        let mut other_source = view.clone();
        other_source.request.source = RequestSource::Presenter;
        assert!(check(&other_source).is_none());
        view.outcome = Some(DiagnosticOutcome::Cancelled);
        assert!(check(&view).is_none());
    }

    #[test]
    fn drill_requires_exact_terminal_http_failure_and_matching_body() {
        let mut trace = RequestTrace::new(
            metadata(CharacterId::Crazy),
            "",
            DiagnosticsLimits::default(),
        );
        let id = trace.metadata.id;
        trace.configure_redaction(["fixture-key".to_owned()]);
        trace.enable_archive_capture();
        trace.provider_replied(ProviderReply {
            status: Some(400),
            raw_body: "bad input fixture-key".into(),
            answer_text: None,
            complete: false,
            finish_reason: None,
            usage: None,
            elapsed: std::time::Duration::ZERO,
        });
        let mut recovered = trace.clone();
        let mut mismatched = trace.clone();
        trace.outcome(&RequestOutcome::TextGenerationFailed(
            GenerationError::Http(400),
        ));
        assert!(!trace.matches_http_failure(id, 400));
        trace.finished();
        assert!(trace.take_archive_view(false).is_none());
        assert!(trace.view().archive_copy.is_none());
        assert!(trace.matches_http_failure(id, 400));
        assert!(!trace.matches_http_failure(RequestId::new(), 400));
        assert!(!trace.matches_http_failure(id, 403));
        let body = trace.view().provider_response.unwrap().raw_body;
        assert!(body.text.contains("bad input"));
        assert!(!body.text.contains("fixture-key"));
        recovered.cancelled();
        recovered.finished();
        assert!(!recovered.matches_http_failure(id, 400));
        mismatched.outcome(&RequestOutcome::TextGenerationFailed(
            GenerationError::Http(503),
        ));
        mismatched.finished();
        assert!(!mismatched.matches_http_failure(id, 400));
        assert!(!mismatched.matches_http_failure(id, 503));
        let mut repeated = trace.clone();
        repeated.provider_replied(ProviderReply {
            status: Some(400),
            raw_body: "different attempt".into(),
            answer_text: None,
            complete: true,
            finish_reason: None,
            usage: None,
            elapsed: std::time::Duration::ZERO,
        });
        assert!(!repeated.matches_http_failure(id, 400));
        trace.provider_response = None;
        assert!(!trace.matches_http_failure(id, 400));
    }

    #[test]
    fn retention_distinguishes_expired_from_never_seen() {
        let mut store = DiagnosticsStore::new(DiagnosticsLimits::default().with_retention(1, 1));
        let mut first = RequestTrace::new(metadata(CharacterId::Crazy), "one", store.limits());
        first.cancelled();
        first.finished();
        let first_id = first.metadata.id;
        let mut second = RequestTrace::new(metadata(CharacterId::Crazy), "two", store.limits());
        second.cancelled();
        second.finished();
        let second_id = second.metadata.id;
        store.complete(Arc::new(first));
        store.complete(Arc::new(second));
        assert!(matches!(
            store.find(first_id),
            DiagnosticsLookup::Expired { .. }
        ));
        assert!(matches!(store.find(second_id), DiagnosticsLookup::Trace(_)));
        assert!(matches!(
            store.find(RequestId::new()),
            DiagnosticsLookup::Missing
        ));
    }
}
