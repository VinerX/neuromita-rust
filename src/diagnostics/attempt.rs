//! Closed session-log schema. Never serialize requests, endpoints or error strings.
use crate::generation_contract::{GenerationError, ProviderFailureDetail, ProviderKind};
use crate::identity::RequestId;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum ResultKind {
    Success,
    Http(u16),
    Timeout,
    Connection,
    InvalidResponse,
    Unavailable,
    Other,
}

impl ResultKind {
    pub(crate) fn from_error(error: &GenerationError) -> Self {
        match error {
            GenerationError::Http(code) => Self::Http(*code),
            GenerationError::DeadlineExceeded => Self::Timeout,
            GenerationError::Transport(_) => Self::Connection,
            GenerationError::Response(_) | GenerationError::EmptySpoken => Self::InvalidResponse,
            GenerationError::Unavailable(_) => Self::Unavailable,
            _ => Self::Other,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attempt {
    /// Correlation is a tracing field, never part of the attempt_v1 JSON.
    #[serde(skip)]
    pub request_id: Option<RequestId>,
    pub provider: String,
    pub model: String,
    pub number: usize,
    pub result: ResultKind,
    pub retry_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<ProviderFailureDetail>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
}

fn valid_model(model: &str) -> bool {
    let lower = model.to_ascii_lowercase();
    !model.is_empty()
        && model.len() <= 96
        && model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-/:".contains(&b))
        && !model.contains(":/")
        && !model.contains("//")
        && !model.starts_with(['/', '.'])
        && ![
            "sk-", "aiza", "bearer", "token", "secret", "api_key", "ghp_",
        ]
        .iter()
        .any(|key| lower.contains(*key))
        && !model
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|part| part.len() >= 32)
}

impl Attempt {
    pub(crate) fn new(kind: ProviderKind, model: &str, number: usize, secrets: &[String]) -> Self {
        let safe = valid_model(model)
            && !secrets
                .iter()
                .any(|key| !key.is_empty() && model.contains(key.as_str()));
        Self {
            request_id: None,
            provider: match kind {
                ProviderKind::Gemini => "Gemini",
                ProviderKind::OpenAi => "OpenAI",
            }
            .into(),
            model: if safe { model } else { "hidden" }.into(),
            number,
            result: ResultKind::Success,
            retry_ms: None,
            detail: None,
            http_status: None,
        }
    }

    pub(crate) fn emit(&mut self, result: ResultKind, retry_ms: Option<u64>) {
        self.result = result;
        self.retry_ms = retry_ms;
        if result == ResultKind::Success {
            self.detail = None;
            self.http_status = None;
        }
        if let Ok(payload) = serde_json::to_string(self) {
            let id = self.request_id.map(tracing::field::display);
            if result == ResultKind::Success {
                tracing::info!(target: "neuromita::diagnostics::attempt", request_id = id, "attempt_v1 {payload}");
            } else {
                tracing::warn!(target: "neuromita::diagnostics::attempt", request_id = id, "attempt_v1 {payload}");
            }
        }
        self.number += 1;
        self.detail = None;
        self.http_status = None;
    }

    pub fn parse(line: &str) -> Option<Self> {
        let (_, message) = line.split_once("neuromita::diagnostics::attempt: ")?;
        let (_, payload) = message.split_once("attempt_v1 ")?;
        let (json, request_id) = match payload.trim_end().rsplit_once(" request_id=") {
            Some((json, raw)) => {
                let id = uuid::Uuid::try_parse(raw).ok()?;
                if id.is_nil() || id.hyphenated().to_string() != raw {
                    return None;
                }
                (json, Some(RequestId(id)))
            }
            None => (payload, None),
        };
        let mut event: Self = serde_json::from_str(json).ok()?;
        event.request_id = request_id;
        (matches!(event.provider.as_str(), "OpenAI" | "Gemini")
            && valid_model(&event.model)
            && event.number > 0
            && event.http_status.is_none_or(|n| (100..600).contains(&n))
            && !matches!(event.result, ResultKind::Http(n) if !(100..600).contains(&n)))
        .then_some(event)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn session_formatter_round_trip() {
        #[derive(Clone, Default)]
        struct Buffer(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
        impl std::io::Write for Buffer {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let buffer = Buffer::default();
        let writer = buffer.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_target(true)
            .with_file(true)
            .with_line_number(true)
            .with_writer(move || writer.clone())
            .finish();
        let id = RequestId::new();
        tracing::subscriber::with_default(subscriber, || {
            let mut log = Attempt {
                request_id: Some(id),
                provider: "OpenAI".into(),
                model: "org/test".into(),
                number: 1,
                result: ResultKind::Success,
                retry_ms: None,
                detail: None,
                http_status: None,
            };
            log.emit(ResultKind::Http(503), Some(100));
            log.detail = Some(ProviderFailureDetail::IncompleteStream);
            log.http_status = Some(200);
            log.emit(ResultKind::InvalidResponse, None);
            log.request_id = None;
            log.emit(ResultKind::Timeout, None);
        });
        let text = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
        let events: Vec<_> = text.lines().filter_map(Attempt::parse).collect();
        assert_eq!(events.len(), 3);
        assert_eq!(events[0].request_id, Some(id));
        assert_eq!(events[1].request_id, Some(id));
        assert_eq!(events[2].request_id, None);
        let first = text.lines().next().unwrap();
        assert!(first.ends_with(&format!(" request_id={id}")));
        assert!(!first.contains("\"request_id\""));
        assert!(Attempt::parse(&format!("{first} request_id={id}")).is_none());
        assert!(Attempt::parse(&first.replace(&id.to_string(), "private")).is_none());
        assert_eq!(events[0].result, ResultKind::Http(503));
        assert_eq!(events[1].number, 2);
        assert_eq!(
            events[1].detail,
            Some(ProviderFailureDetail::IncompleteStream)
        );
        assert_eq!(events[1].http_status, Some(200));
        assert_eq!(events[2].result, ResultKind::Timeout);
        assert_eq!(events[2].retry_ms, None);
        assert_eq!(events[2].detail, None);
        assert_eq!(events[2].http_status, None);
    }

    #[test]
    fn failures_do_not_reuse_response_status_or_error_text() {
        assert_eq!(
            ResultKind::from_error(&GenerationError::Http(503)),
            ResultKind::Http(503)
        );
        assert_eq!(
            ResultKind::from_error(&GenerationError::DeadlineExceeded),
            ResultKind::Timeout
        );
        assert_eq!(
            ResultKind::from_error(&GenerationError::Transport("secret".into())),
            ResultKind::Connection
        );
        for value in [
            "sk-test",
            "AIzaHello",
            "a\\b",
            "https://host",
            "x?key=1",
            "x\ny",
            "Bearer abc",
        ] {
            assert!(!valid_model(value));
        }
        assert!(valid_model("org/qwen-3.5:free"));
    }
}
