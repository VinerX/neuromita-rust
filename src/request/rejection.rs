//! Only closed labels cross from an untrusted provider error into diagnostics.
use serde::{Deserialize, Serialize};
use serde_json::Value;

macro_rules! labels {
    ($name:ident { $($variant:ident => $label:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        pub enum $name {
            $(#[serde(rename = $label)] $variant),+
        }
        impl $name {
            pub const fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $label),+ }
            }
            pub fn from_label(label: &str) -> Option<Self> {
                match label { $($label => Some(Self::$variant),)+ _ => None }
            }
        }
    };
}

labels!(RejectionCategory {
    InvalidRequest => "invalid_request",
    MissingSession => "missing_session",
    UnsupportedParameter => "unsupported_parameter",
    InvalidParameter => "invalid_parameter",
    ContextLength => "context_length",
    Authentication => "authentication",
    Permission => "permission",
    ModelNotFound => "model_not_found",
    RateLimit => "rate_limit",
    Quota => "quota",
    ServiceUnavailable => "service_unavailable",
    ContentPolicy => "content_policy",
    InvalidJson => "invalid_json",
    InvalidResponse => "invalid_response",
    Unknown => "unknown",
});

labels!(RejectionField {
    OpenCodeSession => "x-opencode-session",
    Model => "model", Messages => "messages", Input => "input", Contents => "contents",
    Temperature => "temperature", TopP => "top_p", TopK => "top_k",
    MaxTokens => "max_tokens", MaxCompletionTokens => "max_completion_tokens",
    MaxOutputTokens => "max_output_tokens", ResponseFormat => "response_format",
    ResponseSchema => "response_schema", ResponseMimeType => "response_mime_type",
    Tools => "tools", ToolChoice => "tool_choice", ToolCalls => "tool_calls",
    ParallelToolCalls => "parallel_tool_calls", Reasoning => "reasoning",
    ReasoningContent => "reasoning_content", ReasoningEffort => "reasoning_effort",
    Thinking => "thinking", Stream => "stream", StreamOptions => "stream_options",
    PresencePenalty => "presence_penalty", FrequencyPenalty => "frequency_penalty",
    Stop => "stop", Seed => "seed",
});

labels!(RejectionCode {
    UnsupportedParameter => "unsupported_parameter", UnsupportedValue => "unsupported_value",
    InvalidParameter => "invalid_parameter", InvalidValue => "invalid_value",
    MissingRequiredParameter => "missing_required_parameter", InvalidType => "invalid_type",
    InvalidRequestError => "invalid_request_error", InvalidArgument => "INVALID_ARGUMENT",
    ContextLengthExceeded => "context_length_exceeded", ModelNotFound => "model_not_found",
    InvalidApiKey => "invalid_api_key", ApiKeyInvalid => "API_KEY_INVALID",
    Unauthenticated => "UNAUTHENTICATED", PermissionDenied => "PERMISSION_DENIED",
    RateLimitExceeded => "rate_limit_exceeded", ResourceExhausted => "RESOURCE_EXHAUSTED",
    InsufficientQuota => "insufficient_quota", Unavailable => "UNAVAILABLE",
    ContentPolicyViolation => "content_policy_violation", InvalidJson => "invalid_json",
    NotFound => "NOT_FOUND", Internal => "INTERNAL",
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderRejection {
    pub category: RejectionCategory,
    pub field: Option<RejectionField>,
    pub code: Option<RejectionCode>,
}

impl RejectionField {
    fn parameter(path: &str) -> Option<Self> {
        let path = path
            .strip_prefix("generationConfig.")
            .or_else(|| path.strip_prefix("generation_config."))
            .unwrap_or(path);
        if let Some((index, suffix)) = path
            .strip_prefix("messages[")
            .and_then(|s| s.split_once("]."))
            && !index.is_empty()
            && index.bytes().all(|b| b.is_ascii_digit())
        {
            return match suffix {
                "reasoning_content" => Some(Self::ReasoningContent),
                "tool_calls" => Some(Self::ToolCalls),
                _ => None,
            };
        }
        match path {
            "maxOutputTokens" => Some(Self::MaxOutputTokens),
            "topP" => Some(Self::TopP),
            "topK" => Some(Self::TopK),
            "responseSchema" => Some(Self::ResponseSchema),
            "responseMimeType" => Some(Self::ResponseMimeType),
            "thinkingConfig" => Some(Self::Thinking),
            "text.format" => Some(Self::ResponseFormat),
            _ => Self::from_label(path),
        }
    }
}

impl ProviderRejection {
    pub(super) fn from_response(status: Option<u16>, raw: &str) -> Option<Self> {
        let status = status?;
        let failed = !(200..300).contains(&status);
        const LIMIT: usize = 64 * 1024;
        let mut start = raw.len().saturating_sub(LIMIT);
        while !raw.is_char_boundary(start) {
            start += 1;
        }
        let body = &raw[start..];
        if failed || body.contains("\"error\"") || body.contains("\"blockReason\"") {
            if raw.len() <= LIMIT
                && let Ok(value) = serde_json::from_str::<Value>(body)
            {
                if let Some(reason) = Self::envelope(status, &value) {
                    return Some(reason);
                }
            } else {
                for line in body.lines().rev().take(32) {
                    if let Some(data) = line.strip_prefix("data:")
                        && let Ok(value) = serde_json::from_str::<Value>(data)
                        && let Some(reason) = Self::envelope(status, &value)
                    {
                        return Some(reason);
                    }
                }
            }
        }
        failed.then(|| Self::classify(status, &Value::Null))
    }

    pub(super) fn for_failure(
        status: Option<u16>,
        error: &crate::generation::GenerationError,
    ) -> Option<Self> {
        use crate::generation::GenerationError;
        let category = match error {
            GenerationError::Response(reason)
                if matches!(
                    reason.as_str(),
                    "invalid Gemini JSON"
                        | "provider returned invalid JSON"
                        | "invalid Gemini SSE JSON"
                        | "invalid OpenAI SSE JSON"
                ) =>
            {
                RejectionCategory::InvalidJson
            }
            GenerationError::Response(_) | GenerationError::EmptySpoken => {
                RejectionCategory::InvalidResponse
            }
            GenerationError::Http(code) => return Some(Self::classify(*code, &Value::Null)),
            _ => return None,
        };
        status.map(|_| Self {
            category,
            field: None,
            code: None,
        })
    }

    fn envelope(status: u16, body: &Value) -> Option<Self> {
        if !(200..300).contains(&status)
            && !body["error"].is_object()
            && body["message"].is_string()
        {
            return Some(Self::classify(status, body));
        }
        if body["error"].is_object() || body["error"].is_string() {
            return Some(Self::classify(status, &body["error"]));
        }
        body["promptFeedback"]["blockReason"]
            .is_string()
            .then_some(Self {
                category: RejectionCategory::ContentPolicy,
                field: None,
                code: None,
            })
    }

    fn classify(status: u16, error: &Value) -> Self {
        use RejectionCategory as C;
        use RejectionCode as K;
        let status = error["code"]
            .as_u64()
            .and_then(|code| u16::try_from(code).ok())
            .or_else(|| error["code"].as_str()?.parse::<u16>().ok())
            .filter(|code| (200..300).contains(&status) && matches!(code, 429 | 503))
            .unwrap_or(status);
        let details = error["details"].as_array().into_iter().flatten();
        let code = error["code"]
            .as_str()
            .and_then(K::from_label)
            .or_else(|| {
                details
                    .clone()
                    .find_map(|d| d["reason"].as_str().and_then(K::from_label))
            })
            .or_else(|| error["status"].as_str().and_then(K::from_label))
            .or_else(|| error["type"].as_str().and_then(K::from_label));
        let field = error["param"]
            .as_str()
            .and_then(RejectionField::parameter)
            .or_else(|| {
                details
                    .filter_map(|d| d["fieldViolations"].as_array())
                    .flatten()
                    .find_map(|v| v["field"].as_str().and_then(RejectionField::parameter))
            });
        let message = error["message"]
            .as_str()
            .or_else(|| error.as_str())
            .unwrap_or("");
        let hint = message.to_ascii_lowercase();
        if hint.contains("x-opencode-session")
            && [
                "missing",
                "required",
                "must provide",
                "must include",
                "not present",
            ]
            .iter()
            .any(|key| hint.contains(key))
        {
            return Self {
                category: C::MissingSession,
                field: Some(RejectionField::OpenCodeSession),
                code,
            };
        }
        let unsupported =
            hint.starts_with("unsupported parameter:") || hint.starts_with("unsupported value:");
        let field = field.or_else(|| {
            if status == 400
                && let Some((prefix, _)) =
                    hint.split_once(" in the thinking mode must be passed back")
                && let Some(name) = prefix.split_whitespace().next_back()
                && name.trim_matches('`') == RejectionField::ReasoningContent.as_str()
            {
                return Some(RejectionField::ReasoningContent);
            }
            if !unsupported {
                return None;
            }
            let (_, rest) = message.split_once(':')?;
            let rest = rest.trim_start();
            let quote = rest.chars().next()?;
            if !matches!(quote, '\'' | '"' | '`') {
                return None;
            }
            RejectionField::parameter(rest[1..].split_once(quote)?.0)
        });
        let category = match code {
            Some(K::UnsupportedParameter) => C::UnsupportedParameter,
            Some(
                K::UnsupportedValue
                | K::InvalidParameter
                | K::InvalidType
                | K::InvalidValue
                | K::MissingRequiredParameter,
            ) => C::InvalidParameter,
            Some(K::ContextLengthExceeded) => C::ContextLength,
            Some(K::ModelNotFound) => C::ModelNotFound,
            Some(K::InvalidApiKey | K::ApiKeyInvalid | K::Unauthenticated) => C::Authentication,
            Some(K::PermissionDenied) => C::Permission,
            Some(K::RateLimitExceeded | K::ResourceExhausted) => C::RateLimit,
            Some(K::InsufficientQuota) => C::Quota,
            Some(K::Unavailable | K::Internal) => C::ServiceUnavailable,
            Some(K::ContentPolicyViolation) => C::ContentPolicy,
            Some(K::InvalidJson) => C::InvalidJson,
            _ if status == 401 => C::Authentication,
            _ if status == 403 => C::Permission,
            _ if status == 429 => C::RateLimit,
            _ if (500..600).contains(&status) => C::ServiceUnavailable,
            _ if hint.starts_with("unsupported parameter:") => C::UnsupportedParameter,
            _ if hint.starts_with("invalid json payload") => C::InvalidJson,
            _ if hint.starts_with("this model's maximum context length") => C::ContextLength,
            _ if field.is_some() => C::InvalidParameter,
            Some(K::InvalidArgument | K::InvalidRequestError) => C::InvalidRequest,
            _ if matches!(status, 400 | 422) => C::InvalidRequest,
            _ => C::Unknown,
        };
        Self {
            category,
            field,
            code,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn missing_reasoning_history_is_identified_without_logging_provider_text() {
        for field in ["reasoning_content", "`reasoning_content`"] {
            let body = json!({"error":{
                "message": format!("The {field} in the thinking mode must be passed back to the API. private"),
                "param": null,
                "type": "invalid_request_error"
            }});
            let rejection = ProviderRejection::from_response(Some(400), &body.to_string()).unwrap();
            assert_eq!(rejection.field, Some(RejectionField::ReasoningContent));
            assert_eq!(rejection.category, RejectionCategory::InvalidParameter);
            assert!(
                !serde_json::to_string(&rejection)
                    .unwrap()
                    .contains("private")
            );
        }
        for (message, param, expected) in [
            ("reasoning_content mentioned in user text", None, None),
            (
                "reasoning_content_extra in the thinking mode must be passed back",
                None,
                None,
            ),
            (
                "reasoning_content ignored; tools must be passed back",
                None,
                None,
            ),
            (
                "reasoning_content in the thinking mode must be passed back",
                Some("tools"),
                Some(RejectionField::Tools),
            ),
        ] {
            let body = json!({"error":{"message":message,"param":param}});
            let rejection = ProviderRejection::from_response(Some(400), &body.to_string()).unwrap();
            assert_eq!(rejection.field, expected);
        }
    }

    #[test]
    fn provider_session_errors_are_classified_without_echoing_echoed_identifiers() {
        for body in [
            json!({"error":{"message":"Missing x-opencode-session header; key=private"}}),
            json!({"message":"X-OpenCode-Session is required. private"}),
        ] {
            let reason = ProviderRejection::from_response(Some(400), &body.to_string()).unwrap();
            assert_eq!(reason.category, RejectionCategory::MissingSession);
            assert_eq!(reason.field, Some(RejectionField::OpenCodeSession));
            assert!(!serde_json::to_string(&reason).unwrap().contains("private"));
        }
    }

    #[test]
    fn chat_and_gemini_keep_only_recognized_labels() {
        let cases = [
            (
                json!({"error":{"code":"unsupported_parameter","param":"response_format","message":"secret"}}),
                RejectionCategory::UnsupportedParameter,
                RejectionField::ResponseFormat,
                Some(RejectionCode::UnsupportedParameter),
            ),
            (
                json!({"error":{"message":"Unsupported parameter: 'max_tokens' with value secret"}}),
                RejectionCategory::UnsupportedParameter,
                RejectionField::MaxTokens,
                None,
            ),
            (
                json!({"error":{"status":"INVALID_ARGUMENT","code":400,"message":"Invalid JSON payload received. secret",
                "details":[{"fieldViolations":[{"field":"generationConfig.maxOutputTokens","description":"secret"}]}]}}),
                RejectionCategory::InvalidJson,
                RejectionField::MaxOutputTokens,
                Some(RejectionCode::InvalidArgument),
            ),
            (
                json!({"error":{"param":"messages[123].reasoning_content","type":"invalid_request_error"}}),
                RejectionCategory::InvalidParameter,
                RejectionField::ReasoningContent,
                Some(RejectionCode::InvalidRequestError),
            ),
        ];
        for (body, category, field, code) in cases {
            let rejection = ProviderRejection::from_response(Some(400), &body.to_string()).unwrap();
            assert_eq!(
                rejection,
                ProviderRejection {
                    category,
                    field: Some(field),
                    code
                }
            );
            let safe = serde_json::to_string(&rejection).unwrap();
            assert!(!safe.contains("secret") && !safe.contains("123"));
            assert_eq!(
                serde_json::from_str::<ProviderRejection>(&safe).unwrap(),
                rejection
            );
        }
    }

    #[test]
    fn streaming_error_survives_a_window_start_inside_a_utf8_character() {
        let event = r#"data: {"error":{"message":"invalid request"}}"#;
        for split in 1..4 {
            let padding = "x".repeat(64 * 1024 + split - "😀\n".len() - event.len());
            let raw = format!("😀{padding}\n{event}");
            assert!(ProviderRejection::from_response(Some(200), &raw).is_some());
        }
    }

    #[test]
    fn malformed_success_is_distinct_from_an_http_rejection() {
        use crate::generation::GenerationError;
        for (detail, category) in [
            (
                "provider returned invalid JSON",
                RejectionCategory::InvalidJson,
            ),
            ("invalid Gemini SSE JSON", RejectionCategory::InvalidJson),
            ("secret provider data", RejectionCategory::InvalidResponse),
        ] {
            let failure = GenerationError::Response(detail.into());
            assert_eq!(
                ProviderRejection::for_failure(Some(200), &failure),
                Some(ProviderRejection {
                    category,
                    field: None,
                    code: None
                })
            );
        }
        assert!(
            ProviderRejection::for_failure(Some(503), &GenerationError::DeadlineExceeded).is_none()
        );
    }

    #[test]
    fn status_fallbacks_do_not_echo_arbitrary_error_values() {
        for (status, category) in [
            (400, RejectionCategory::InvalidRequest),
            (429, RejectionCategory::RateLimit),
            (503, RejectionCategory::ServiceUnavailable),
        ] {
            for body in [
                "not JSON: secret",
                r#"{"error":{"param":"temperature=secret","code":"sk-secret","message":"Bearer secret"}}"#,
            ] {
                assert_eq!(
                    ProviderRejection::from_response(Some(status), body),
                    Some(ProviderRejection {
                        category,
                        field: None,
                        code: None
                    })
                );
            }
        }
        assert_eq!(
            ProviderRejection::from_response(
                Some(429),
                r#"{"error":{"code":"insufficient_quota"}}"#
            )
            .unwrap()
            .category,
            RejectionCategory::Quota
        );
        assert!(
            ProviderRejection::from_response(Some(200), r#"{"error":null,"choices":[]}"#).is_none()
        );
        let sse = "data: {\"error\":{\"code\":\"context_length_exceeded\",\"message\":\"secret\"}}\r\n\r\n";
        assert_eq!(
            ProviderRejection::from_response(Some(200), sse)
                .unwrap()
                .category,
            RejectionCategory::ContextLength
        );
    }

    #[test]
    fn overloaded_provider_codes_inside_success_responses_keep_their_category() {
        assert_eq!(
            ProviderRejection::from_response(Some(429), r#"{"error":{"code":503}}"#)
                .unwrap()
                .category,
            RejectionCategory::RateLimit
        );
        for (status, category) in [
            (429, RejectionCategory::RateLimit),
            (503, RejectionCategory::ServiceUnavailable),
        ] {
            let body = json!({"error":{"code":status,"message":"private overload"}});
            assert_eq!(
                ProviderRejection::from_response(Some(200), &body.to_string())
                    .unwrap()
                    .category,
                category
            );
            let sse = format!("data: {body}\n\n");
            assert_eq!(
                ProviderRejection::from_response(Some(200), &sse)
                    .unwrap()
                    .category,
                category
            );
            let string_code = format!("data: {{\"error\":{{\"code\":\"{status}\"}}}}\n\n");
            assert_eq!(
                ProviderRejection::from_response(Some(200), &string_code)
                    .unwrap()
                    .category,
                category
            );
        }
    }
}
