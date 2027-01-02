use super::{GenerationError, GenerationObserver, ProviderReply, ProviderUsage};
use crate::generation_contract::ProviderFailureDetail;
use std::{sync::Arc, time::Instant};

const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
const MAX_SSE_EVENT_BYTES: usize = 1024 * 1024;
const MAX_RETRIES: u8 = 4;

#[derive(Default)]
pub(crate) struct ResponseMetadata {
    pub answer_text: Option<Arc<str>>,
    pub finish_reason: Option<Arc<str>>,
    pub usage: Option<ProviderUsage>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NativeCall {
    pub id: String,
    pub name: String,
    pub args: String,
    pub metadata: Option<serde_json::Value>,
}

pub(crate) enum NativeEvent {
    Start {
        id: String,
        name: String,
        arguments: String,
        metadata: Option<serde_json::Value>,
    },
    Arguments(String),
    Complete(String),
}

pub(crate) struct StreamUpdate {
    pub delta: String,
    pub native: Option<NativeEvent>,
    pub finish_reason: Option<String>,
    pub usage: Option<ProviderUsage>,
    pub terminal: bool,
}

impl StreamUpdate {
    pub fn progress(delta: impl Into<String>) -> Self {
        Self {
            delta: delta.into(),
            native: None,
            finish_reason: None,
            usage: None,
            terminal: false,
        }
    }
}

pub(crate) struct StreamResult {
    pub text: String,
    pub native_call: Option<NativeCall>,
    pub finish_reason: Option<String>,
}

#[derive(Debug)]
pub(super) struct StreamRejection {
    error: GenerationError,
    pub(super) detail: ProviderFailureDetail,
    pub(super) finish_reason: Option<&'static str>,
}

impl StreamRejection {
    pub(super) fn incomplete(error: GenerationError, finish_reason: Option<&'static str>) -> Self {
        Self {
            error,
            detail: ProviderFailureDetail::IncompleteAnswer,
            finish_reason,
        }
    }
}

impl From<GenerationError> for StreamRejection {
    fn from(error: GenerationError) -> Self {
        Self {
            error,
            detail: ProviderFailureDetail::InvalidStream,
            finish_reason: None,
        }
    }
}

pub(super) struct RetryPlan {
    retries: u8,
    policy: crate::settings::DialogueRetries,
}

impl RetryPlan {
    pub(super) fn new(preset: u8, policy: crate::settings::DialogueRetries) -> Self {
        Self {
            retries: policy.attempts.checked_sub(1).unwrap_or(preset),
            policy,
        }
    }

    pub(super) fn delay(&self, attempt: usize, suggested: Option<u64>) -> u64 {
        if self.policy.fixed_delay {
            return suggested
                .unwrap_or_default()
                .max(u64::from(self.policy.delay_ms))
                .min(u64::from(self.policy.max_delay_ms));
        }
        suggested
            .map(|ms| ms.min(2000))
            .unwrap_or_else(|| 200_u64 << attempt.min(3))
    }
}

fn provider_request_error(error: reqwest::Error) -> GenerationError {
    if error.is_timeout() {
        GenerationError::DeadlineExceeded
    } else {
        GenerationError::Transport(error.without_url().to_string())
    }
}

async fn send_with_retry(
    request: reqwest::RequestBuilder,
    plan: RetryPlan,
    observer: &mut dyn GenerationObserver,
    permission: Option<super::VirtualPrompt<'_>>,
) -> Result<reqwest::Response, GenerationError> {
    let retries = plan.retries;
    if retries > MAX_RETRIES {
        return Err(GenerationError::Response("invalid retry count".into()));
    }
    let original = request;
    for attempt in 0..=usize::from(retries) {
        let next = original.try_clone().ok_or_else(|| {
            GenerationError::Transport("provider request cannot be replayed".into())
        })?;
        if let Some(permission) = permission {
            permission.authorize()?;
        }
        match next.send().await {
            Ok(response) => {
                let status = response.status();
                if !matches!(status.as_u16(), 429 | 500 | 502 | 503 | 504) {
                    return Ok(response);
                }
                let suggested = response
                    .headers()
                    .get(reqwest::header::RETRY_AFTER)
                    .and_then(|value| value.to_str().ok())
                    .and_then(|value| value.parse::<u64>().ok())
                    .map(|seconds| seconds.saturating_mul(1000));
                if attempt == usize::from(retries) {
                    if let Some(ms) = suggested {
                        observer.retry_after(ms);
                    }
                    return Ok(response);
                }
                let delay = plan.delay(attempt, suggested);
                drop(response);
                observer.retry_scheduled(Some(status.as_u16()), attempt + 2, retries + 1, delay);
                tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
            }
            Err(error) => {
                if error.is_connect() {
                    observer.failure_detail(ProviderFailureDetail::Connect);
                }
                if attempt == usize::from(retries) || !error.is_connect() {
                    return Err(provider_request_error(error));
                }
                let delay = plan.delay(attempt, None);
                observer.retry_scheduled(None, attempt + 2, retries + 1, delay);
                tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
            }
        }
    }
    unreachable!("all retry attempts return")
}

pub(super) async fn send_json(
    permission: Option<super::VirtualPrompt<'_>>,
    request: reqwest::RequestBuilder,
    plan: RetryPlan,
    observer: &mut dyn GenerationObserver,
    metadata: impl Fn(&[u8]) -> ResponseMetadata,
) -> Result<Vec<u8>, GenerationError> {
    let started = Instant::now();
    let mut response = match send_with_retry(request, plan, observer, permission).await {
        Ok(response) => response,
        Err(error) => {
            observer.failed(&error);
            return Err(error);
        }
    };
    let status = response.status();
    let mut bytes = Vec::new();
    loop {
        let chunk = match response.chunk().await {
            Ok(chunk) => chunk,
            Err(error) => {
                observer.failure_detail(ProviderFailureDetail::ReadBody);
                let error = provider_request_error(error);
                observer.response_received(ProviderReply {
                    status: Some(status.as_u16()),
                    raw_body: String::from_utf8_lossy(&bytes).into_owned().as_str().into(),
                    answer_text: None,
                    complete: false,
                    finish_reason: None,
                    usage: None,
                    elapsed: started.elapsed(),
                });
                observer.failed(&error);
                return Err(error);
            }
        };
        let Some(chunk) = chunk else {
            break;
        };
        if bytes.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
            let remaining = MAX_RESPONSE_BYTES.saturating_sub(bytes.len());
            bytes.extend_from_slice(&chunk[..remaining.min(chunk.len())]);
            observer.response_received(ProviderReply {
                status: Some(status.as_u16()),
                raw_body: String::from_utf8_lossy(&bytes).into_owned().as_str().into(),
                answer_text: None,
                complete: false,
                finish_reason: None,
                usage: None,
                elapsed: started.elapsed(),
            });
            observer.failure_detail(ProviderFailureDetail::ResponseTooLarge);
            let error = GenerationError::Response("response exceeds 8 MiB".into());
            observer.failed(&error);
            return Err(error);
        }
        bytes.extend_from_slice(&chunk);
    }
    let raw_body = String::from_utf8_lossy(&bytes).into_owned();
    let observation = metadata(&bytes);
    observer.response_received(ProviderReply {
        status: Some(status.as_u16()),
        raw_body: raw_body.as_str().into(),
        answer_text: observation.answer_text,
        complete: true,
        finish_reason: observation.finish_reason,
        usage: observation.usage,
        elapsed: started.elapsed(),
    });
    if !status.is_success() {
        let error = GenerationError::Http(status.as_u16());
        observer.failed(&error);
        return Err(error);
    }
    Ok(bytes)
}

#[derive(Default)]
struct SseDecoder {
    pending: Vec<u8>,
    data: Option<String>,
}

impl SseDecoder {
    fn feed(&mut self, chunk: &[u8]) -> Result<Vec<String>, GenerationError> {
        let mut events = Vec::new();
        for part in chunk.split_inclusive(|&byte| byte == b'\n') {
            let fragment = part.strip_suffix(b"\n").unwrap_or(part);
            if fragment.len() > MAX_SSE_EVENT_BYTES - self.pending.len() {
                return Err(GenerationError::Response("SSE line exceeds 1 MiB".into()));
            }
            self.pending.extend_from_slice(fragment);
            if part.len() == fragment.len() {
                break;
            }
            let line = self.pending.strip_suffix(b"\r").unwrap_or(&self.pending);
            if line.is_empty() {
                if let Some(data) = self.data.take() {
                    events.push(data);
                }
            } else if let Some(data) = line.strip_prefix(b"data:") {
                let data = data.strip_prefix(b" ").unwrap_or(data);
                let text = std::str::from_utf8(data)
                    .map_err(|_| GenerationError::Response("invalid SSE UTF-8".into()))?;
                let prefix = self.data.as_ref().map_or(0, |s| s.len() + 1);
                if prefix + text.len() > MAX_SSE_EVENT_BYTES {
                    return Err(GenerationError::Response("SSE event exceeds 1 MiB".into()));
                }
                let event = self.data.get_or_insert_with(String::new);
                if prefix > 0 {
                    event.push('\n');
                }
                event.push_str(text);
            }
            self.pending.clear();
        }
        Ok(events)
    }

    fn complete(&self) -> bool {
        self.pending.is_empty() && self.data.is_none()
    }
}

pub(super) async fn send_sse<E: Into<StreamRejection>>(
    request: reqwest::RequestBuilder,
    plan: RetryPlan,
    observer: &mut dyn GenerationObserver,
    mut parse: impl FnMut(&str) -> Result<StreamUpdate, E>,
    requires_done: bool,
) -> Result<StreamResult, GenerationError> {
    let started = Instant::now();
    let mut response = match send_with_retry(request, plan, observer, None).await {
        Ok(response) => response,
        Err(error) => {
            observer.failed(&error);
            return Err(error);
        }
    };
    let status = response.status();
    let mut raw = Vec::new();
    let mut decoder = SseDecoder::default();
    let mut text = String::new();
    let mut native_call: Option<NativeCall> = None;
    let mut finish_reason = None;
    let mut usage = None;
    let mut terminal = false;
    let mut done_marker = false;
    let mut failure = None;
    let mut detail = Some(ProviderFailureDetail::InvalidStream);

    loop {
        let chunk = match response.chunk().await {
            Ok(Some(chunk)) => chunk,
            Ok(None) => break,
            Err(error) => {
                failure = Some(provider_request_error(error));
                detail = Some(ProviderFailureDetail::ReadBody);
                break;
            }
        };
        if raw.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
            detail = Some(ProviderFailureDetail::ResponseTooLarge);
            failure = Some(GenerationError::Response(
                "SSE response exceeds 8 MiB".into(),
            ));
            break;
        }
        if status.is_success() && raw.is_empty() && !chunk.is_empty() {
            observer.stream_body_started();
        }
        raw.extend_from_slice(&chunk);
        if !status.is_success() {
            continue;
        }
        match decoder.feed(&chunk) {
            Ok(events) => {
                for event in events {
                    if event == "[DONE]" {
                        done_marker = true;
                        continue;
                    }
                    if done_marker {
                        failure = Some(GenerationError::Response(
                            "SSE events received after completion".into(),
                        ));
                        break;
                    }
                    match parse(&event) {
                        Ok(update) => {
                            if terminal
                                && (!update.delta.is_empty()
                                    || update.native.is_some()
                                    || update.terminal
                                    || update.finish_reason.is_some())
                            {
                                failure = Some(GenerationError::Response(
                                    "SSE emitted content after completion".into(),
                                ));
                                break;
                            }
                            if let Some(native) = update.native {
                                let next = match native {
                                    NativeEvent::Start {
                                        id,
                                        name,
                                        arguments,
                                        metadata,
                                    } => {
                                        if native_call.is_some()
                                            || !text.is_empty()
                                            || arguments.len() > 16_384
                                        {
                                            Err(GenerationError::Response(
                                                "multiple or mixed native tool calls".into(),
                                            ))
                                        } else {
                                            native_call = Some(NativeCall {
                                                id,
                                                name,
                                                args: arguments,
                                                metadata,
                                            });
                                            Ok(())
                                        }
                                    }
                                    NativeEvent::Arguments(part) => match native_call.as_mut() {
                                        Some(call)
                                            if call.args.len().saturating_add(part.len())
                                                <= 16_384 =>
                                        {
                                            call.args.push_str(&part);
                                            Ok(())
                                        }
                                        _ => Err(GenerationError::Response(
                                            "tool arguments without a bounded call".into(),
                                        )),
                                    },
                                    NativeEvent::Complete(arguments) => {
                                        match native_call.as_mut() {
                                            Some(call)
                                                if arguments.len() <= 16_384
                                                    && (call.args.is_empty()
                                                        || call.args == arguments) =>
                                            {
                                                call.args = arguments;
                                                Ok(())
                                            }
                                            _ => Err(GenerationError::Response(
                                                "tool call arguments mismatch".into(),
                                            )),
                                        }
                                    }
                                };
                                if let Err(error) = next {
                                    failure = Some(error);
                                    break;
                                }
                            }
                            if !update.delta.is_empty() {
                                if native_call.is_some() {
                                    failure = Some(GenerationError::Response(
                                        "native tool call mixed with assistant text".into(),
                                    ));
                                    break;
                                }
                                if text.len().saturating_add(update.delta.len())
                                    > MAX_RESPONSE_BYTES
                                {
                                    failure = Some(GenerationError::Response(
                                        "streamed answer exceeds 8 MiB".into(),
                                    ));
                                    break;
                                }
                                text.push_str(&update.delta);
                                observer.stream_delta(&update.delta);
                            }
                            if let Some(reason) = update.finish_reason {
                                finish_reason = Some(reason);
                            }
                            if let Some(counts) = update.usage {
                                usage = Some(counts);
                            }
                            terminal |= update.terminal;
                        }
                        Err(error) => {
                            let rejection: StreamRejection = error.into();
                            if let Some(reason) = rejection.finish_reason {
                                finish_reason = Some(reason.to_owned());
                            }
                            failure = Some(rejection.error);
                            detail = Some(rejection.detail);
                            break;
                        }
                    }
                }
                if failure.is_some() {
                    break;
                }
            }
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
        if failure.is_none() && terminal && (!requires_done || done_marker) && decoder.complete() {
            break;
        }
    }

    if failure.is_none() && !status.is_success() {
        failure = Some(GenerationError::Http(status.as_u16()));
        detail = None;
    }
    if failure.is_none() && (!terminal || (requires_done && !done_marker) || !decoder.complete()) {
        detail = Some(ProviderFailureDetail::IncompleteStream);
        failure = Some(GenerationError::Response(
            "SSE stream terminated before completion".into(),
        ));
    }
    let complete = failure.is_none();
    observer.response_received(ProviderReply {
        status: Some(status.as_u16()),
        raw_body: String::from_utf8_lossy(&raw).into_owned().into(),
        answer_text: (!text.is_empty()).then(|| Arc::from(text.as_str())),
        complete,
        finish_reason: finish_reason.as_deref().map(Arc::from),
        usage,
        elapsed: started.elapsed(),
    });
    if let Some(error) = failure {
        if let Some(detail) = detail {
            observer.failure_detail(detail);
        }
        observer.failed(&error);
        return Err(error);
    }
    Ok(StreamResult {
        text,
        native_call,
        finish_reason,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sse_handles_split_frames_multiline_payload_and_crlf() {
        let mut parser = SseDecoder::default();
        assert!(
            parser
                .feed(b": keepalive\r\ndata: {\"x\":")
                .unwrap()
                .is_empty()
        );
        assert_eq!(parser.feed(b"1}\r\n\r\n").unwrap(), ["{\"x\":1}"]);
        assert!(
            parser
                .feed(b"event: update\ndata: hello\n")
                .unwrap()
                .is_empty()
        );
        assert_eq!(parser.feed(b"data: world\n\n").unwrap(), ["hello\nworld"]);
        assert!(parser.complete());
    }

    #[test]
    fn sse_limits_individual_events_independently_of_chunk_boundaries() {
        let payload = "x".repeat(MAX_SSE_EVENT_BYTES / 2);
        let wire = format!("data: {payload}\r\n\r\ndata: {payload}\r\n\r\n");
        let mut decoder = SseDecoder::default();
        assert_eq!(
            decoder.feed(wire.as_bytes()).unwrap(),
            [payload.as_str(), payload.as_str()]
        );
        assert!(decoder.complete());
        for chunk in format!("data:{payload}\ndata:{payload}")
            .as_bytes()
            .chunks(31)
        {
            assert!(decoder.feed(chunk).unwrap().is_empty());
        }
        assert!(decoder.feed(b"\n").is_err());
    }

    #[test]
    fn sse_decoding_is_independent_of_utf8_and_crlf_chunk_boundaries() {
        let wire =
            ": keepalive\r\ndata: привет\r\ndata:\r\ndata: 🌟\r\n\r\ndata: last\n\n".as_bytes();
        let expected = ["привет\n\n🌟", "last"];
        for split in 0..=wire.len() {
            let mut decoder = SseDecoder::default();
            let mut events = decoder.feed(&wire[..split]).unwrap();
            events.extend(decoder.feed(&wire[split..]).unwrap());
            assert_eq!(events, expected, "split at {split}");
            assert!(decoder.complete());
        }
        for width in 1..=wire.len() {
            let mut decoder = SseDecoder::default();
            let events = wire
                .chunks(width)
                .flat_map(|chunk| decoder.feed(chunk).unwrap())
                .collect::<Vec<_>>();
            assert_eq!(events, expected, "chunk width {width}");
            assert!(decoder.complete());
        }
    }

    #[test]
    fn sse_many_short_events_are_not_a_single_large_line() {
        let wire = "data: {\"ok\":true}\n\n".repeat(70_000);
        assert!(wire.len() > MAX_SSE_EVENT_BYTES);
        for width in [4096, wire.len()] {
            let mut decoder = SseDecoder::default();
            let mut count = 0;
            for chunk in wire.as_bytes().chunks(width) {
                let events = decoder.feed(chunk).unwrap();
                assert!(events.iter().all(|event| event == "{\"ok\":true}"));
                count += events.len();
            }
            assert_eq!(count, 70_000);
            assert!(decoder.complete());
        }
    }

    #[test]
    fn sse_rejects_oversized_unterminated_frame() {
        assert!(
            SseDecoder::default()
                .feed(&vec![b'a'; MAX_SSE_EVENT_BYTES + 1])
                .is_err()
        );
    }
}
