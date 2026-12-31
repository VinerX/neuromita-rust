use neuromita::{
    app::{ApplicationConfig, ApplicationLifecycle, RuntimeLimits},
    character::CharacterId,
    diagnostics::attempt::{Attempt, ResultKind},
    generation::{
        CredentialReference, GenerationPreset, GenerationProvider, ProviderTemplate,
        ResponseGenerator,
        gemini::{GeminiProvider, GeminiRequestOptions, GeminiTemplate, GenerationSettings},
        openai::{OpenAiPresetDefinition, OpenAiProtocol, OpenAiProvider, OpenAiTemplate},
    },
    generation_contract::{GenerationError, ProviderFailureDetail},
    request::{RequestOutcome, RequestState},
};
use serde_json::{Value, json};
use std::{
    num::NonZeroUsize,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    time::timeout,
};

use crate::core_runtime::TEST_LOCK as APPLICATION;

const ANSWER: &str = r#"{"reasoning":"private thought","segments":[{"text":"stream response"}]}"#;

fn event(value: Value) -> String {
    format!("data: {value}\r\n\r\n")
}

fn response_frames(protocol: Option<OpenAiProtocol>) -> Vec<String> {
    let split = ANSWER.find("stream").unwrap() + "stream".len();
    let left = &ANSWER[..split];
    let right = &ANSWER[split..];
    match protocol {
        Some(OpenAiProtocol::Responses) => vec![
            event(json!({"type":"response.output_text.delta","delta":left})),
            event(json!({"type":"response.output_text.delta","delta":right})),
            event(
                json!({"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":5,"output_tokens":7,"total_tokens":12}}}),
            ),
            "data: [DONE]\r\n\r\n".into(),
        ],
        Some(_) => vec![
            event(json!({"choices":[{"index":0,"delta":{"content":left},"finish_reason":null}]})),
            event(json!({"choices":[{"index":0,"delta":{"content":right},"finish_reason":null}]})),
            event(json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]})),
            event(
                json!({"choices":[],"usage":{"prompt_tokens":5,"completion_tokens":7,"total_tokens":12}}),
            ),
            "data: [DONE]\r\n\r\n".into(),
        ],
        None => vec![
            event(json!({"candidates":[{"content":{"parts":[{"text":left}]}}]})),
            event(json!({"candidates":[{"content":{"parts":[{"text":right}]}}]})),
            event(
                json!({"candidates":[{"content":{"parts":[]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":4,"candidatesTokenCount":8,"totalTokenCount":12}}),
            ),
        ],
    }
}

async fn read_request(stream: &mut BufReader<TcpStream>) -> Value {
    let mut len = 0;
    loop {
        let mut line = String::new();
        assert!(stream.read_line(&mut line).await.unwrap() > 0);
        if line == "\r\n" {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            len = value.trim().parse::<usize>().unwrap();
        }
    }
    let mut bytes = vec![0; len];
    stream.read_exact(&mut bytes).await.unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

async fn stream_reply(stream: &mut BufReader<TcpStream>, frames: Vec<String>, stall: bool) {
    let size = frames.iter().map(String::len).sum::<usize>();
    stream.get_mut().write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
    for (i, frame) in frames.into_iter().enumerate() {
        for part in frame.as_bytes().chunks(7) {
            if stream.get_mut().write_all(part).await.is_err() {
                return;
            }
        }
        tokio::time::sleep(Duration::from_millis(if stall && i == 0 {
            600
        } else {
            45
        }))
        .await;
    }
}

fn limits() -> RuntimeLimits {
    let limit = |n| NonZeroUsize::new(n).unwrap();
    RuntimeLimits {
        request_queue: limit(4),
        discovery_buffer: limit(16),
        character_commands: limit(16),
        presenter_updates: limit(16),
        retained_finished: limit(16),
    }
}

async fn run_stream(
    protocol: Option<OpenAiProtocol>,
    truncate: bool,
    retry: bool,
    cancel: bool,
    stall: bool,
) {
    let failures = if !retry {
        0
    } else if protocol.is_none() {
        2
    } else {
        1
    };
    run_stream_with_failures(protocol, truncate, failures, cancel, stall).await;
}

async fn run_stream_with_failures(
    protocol: Option<OpenAiProtocol>,
    truncate: bool,
    failures: usize,
    cancel: bool,
    stall: bool,
) {
    let exhausted = protocol.is_none() && failures == 3;
    let _guard = APPLICATION.lock().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/", listener.local_addr().unwrap());
    let selected = protocol;
    let server = tokio::spawn(async move {
        let attempts = if exhausted { failures } else { failures + 1 };
        for i in 0..attempts {
            let (socket, _) = timeout(Duration::from_secs(5), listener.accept())
                .await
                .unwrap()
                .unwrap();
            let mut stream = BufReader::new(socket);
            let request = read_request(&mut stream).await;
            if selected.is_none() {
                assert_eq!(request["generationConfig"]["candidateCount"], 1);
            } else {
                assert_eq!(request["stream"], true);
            }
            if i < failures {
                let status = if selected == Some(OpenAiProtocol::Responses) {
                    "429 Too Many Requests"
                } else {
                    "503 Service Unavailable"
                };
                stream.get_mut().write_all(format!("HTTP/1.1 {status}\r\nRetry-After: 0\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
                continue;
            }
            let mut frames = response_frames(selected);
            if truncate {
                frames.truncate(1);
            }
            stream_reply(&mut stream, frames, stall).await;
        }
    });
    let (template, provider): (ProviderTemplate, Arc<dyn GenerationProvider>) =
        if let Some(protocol) = protocol {
            let mut options = protocol.options();
            options.stream = true;
            let config = OpenAiPresetDefinition {
                protocol,
                endpoint: format!("{endpoint}chat"),
                model: "stream-fixture".into(),
                credential: None,
                temperature: 0.2,
                max_output_tokens: 256,
                timeout_ms: if stall { 250 } else { 5000 },
                options,
                transforms: protocol.transforms(),
            };
            (
                ProviderTemplate::OpenAi(OpenAiTemplate::new(config, None).unwrap()),
                Arc::new(OpenAiProvider::new().unwrap()),
            )
        } else {
            let options = GeminiRequestOptions {
                stream: true,
                ..Default::default()
            };
            let template = GeminiTemplate::new(
                &endpoint,
                "stream-fixture",
                "fixture-key",
                GenerationSettings::new(
                    0.2,
                    256,
                    Duration::from_millis(if stall { 250 } else { 5000 }),
                )
                .unwrap(),
            )
            .unwrap()
            .with_options(options)
            .unwrap();
            (
                ProviderTemplate::Gemini(template),
                Arc::new(GeminiProvider::new().unwrap()),
            )
        };
    let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
        GenerationPreset::new(template),
        ResponseGenerator::new([provider]).unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    ))
    .await
    .unwrap();
    let request = app
        .presenter()
        .conversation
        .reply(CharacterId::Crazy, "hello".into())
        .unwrap();
    let mut updates = request.observe();
    let mut observed_partial = false;
    let mut observed_spoken = false;
    let mut cancelled = false;
    let final_state = timeout(Duration::from_secs(8), async {
        while let Some(snapshot) = updates.next().await.unwrap() {
            if snapshot.streamed_json.is_some() {
                observed_partial = true;
                if let Some(preview) = &snapshot.streamed_text {
                    observed_spoken = true;
                    assert!(preview.starts_with("stream"), "{preview}");
                    assert!(!preview.contains("private thought"));
                    assert!(!preview.contains("reasoning"));
                    let public = neuromita::server::status(&snapshot);
                    assert_eq!(public["preview_text"], preview.as_ref());
                    assert_eq!(public["provisional"], true);
                    assert!(public.get("streamed_json").is_none());
                }
                if cancel && !cancelled {
                    cancelled = true;
                    request.cancel();
                }
            }
            if snapshot.state.is_terminal() {
                return snapshot.state.clone();
            }
        }
        panic!("request closed without terminal update");
    })
    .await
    .unwrap();
    if exhausted {
        assert!(!observed_partial && !observed_spoken);
    } else if !truncate || cancel {
        assert!(
            observed_partial,
            "streaming must produce provisional request updates"
        );
    }
    if !truncate && !stall && !exhausted {
        assert!(
            observed_spoken,
            "spoken preview should be visible before acceptance"
        );
    }
    let terminal = neuromita::server::status(&request.snapshot());
    assert!(terminal.get("preview_text").is_none());
    assert!(request.snapshot().streamed_text.is_none());
    match final_state {
        RequestState::Cancelled if cancel => {}
        RequestState::Finished(RequestOutcome::Success(response))
            if !truncate && !stall && !exhausted =>
        {
            assert_eq!(&*response.text, "stream response");
        }
        RequestState::Finished(RequestOutcome::TextGenerationFailed(_))
            if truncate || stall || exhausted => {}
        other => panic!("unexpected stream result: {other:?}"),
    }
    app.shutdown().await.unwrap();
    server.await.unwrap();
}

#[tokio::test]
async fn chat_completions_responses_and_gemini_stream_to_request_snapshots() {
    for protocol in [
        Some(OpenAiProtocol::Compatible),
        Some(OpenAiProtocol::Responses),
        None,
    ] {
        run_stream(protocol, false, false, false, false).await;
    }
}

#[tokio::test]
async fn truncated_stream_rejects_response_without_acceptance() {
    run_stream(Some(OpenAiProtocol::Compatible), true, false, false, false).await;
}

#[tokio::test]
async fn gemini_recovers_on_third_attempt_after_two_503s() {
    run_stream(None, false, true, false, false).await;
}

#[tokio::test]
async fn repeated_503_ends_without_provisional_speech_or_acceptance() {
    run_stream_with_failures(None, false, 3, false, false).await;
}

#[tokio::test]
async fn rate_limited_stream_retries_before_reading_body() {
    run_stream(Some(OpenAiProtocol::Responses), false, true, false, false).await;
    run_stream(Some(OpenAiProtocol::Compatible), false, true, false, false).await;
}

#[tokio::test(flavor = "current_thread")]
async fn stream_attempt_logs_distinguish_http_parse_failure_and_retry_success() {
    const KEY: &str = "fixture-only-key";
    const PROMPT: &str = "synthetic input for log privacy";
    const HTTP_BODY: &str = "synthetic HTTP error body";
    const SSE_BODY: &str = "synthetic malformed SSE JSON";
    const ANSWER_BODY: &str = "synthetic malformed answer JSON";
    let protocol = OpenAiProtocol::Compatible;

    #[derive(Clone, Default)]
    struct LogBuffer(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for LogBuffer {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let _guard = APPLICATION.lock().await;
    let buffer = LogBuffer::default();
    let writer = buffer.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_env_filter("off,neuromita::diagnostics=info")
        .with_ansi(false)
        .with_target(true)
        .with_file(true)
        .with_line_number(true)
        .with_writer(move || writer.clone())
        .finish();
    let _subscriber = tracing::subscriber::set_default(subscriber);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let authority = listener.local_addr().unwrap().to_string();
    let endpoint = format!("http://{authority}/chat");
    let server = tokio::spawn(async move {
        for attempt in 0..5 {
            let (socket, _) = timeout(Duration::from_secs(5), listener.accept())
                .await
                .unwrap()
                .unwrap();
            let mut stream = BufReader::new(socket);
            let request = read_request(&mut stream).await;
            assert_eq!(request["stream"], true);
            let prompt = format!("{PROMPT} turn {}", attempt.min(3));
            assert!(request.to_string().contains(&prompt));
            let status = match attempt {
                0 => "400 Bad Request",
                1 => {
                    stream_reply(
                        &mut stream,
                        vec![format!("data: {{!{SSE_BODY}\r\n\r\n")],
                        false,
                    )
                    .await;
                    continue;
                }
                2 => {
                    let frames = vec![
                        event(json!({
                            "choices": [{
                                "index": 0,
                                "delta": {"content": format!("{{!{ANSWER_BODY}")},
                                "finish_reason": null
                            }]
                        })),
                        event(json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]})),
                        "data: [DONE]\r\n\r\n".into(),
                    ];
                    stream_reply(&mut stream, frames, false).await;
                    continue;
                }
                3 => "503 Service Unavailable",
                _ => {
                    stream_reply(&mut stream, response_frames(Some(protocol)), false).await;
                    continue;
                }
            };
            let response = format!(
                "HTTP/1.1 {status}\r\nRetry-After: 0\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{HTTP_BODY} {KEY}",
                HTTP_BODY.len() + 1 + KEY.len()
            );
            stream
                .get_mut()
                .write_all(response.as_bytes())
                .await
                .unwrap();
        }
    });
    let mut options = protocol.options();
    options.stream = true;
    options.max_retries = 1;
    let template = OpenAiTemplate::new(
        OpenAiPresetDefinition {
            protocol,
            endpoint,
            model: "stream-log-fixture".into(),
            credential: Some(CredentialReference::Local("fixture".into())),
            temperature: 0.2,
            max_output_tokens: 256,
            timeout_ms: 5000,
            options,
            transforms: protocol.transforms(),
        },
        Some(KEY),
    )
    .unwrap();
    let provider = Arc::new(OpenAiProvider::new().unwrap()) as Arc<dyn GenerationProvider>;
    let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
        GenerationPreset::new(ProviderTemplate::OpenAi(template)),
        ResponseGenerator::new([provider]).unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    ))
    .await
    .unwrap();

    let mut request_ids = Vec::new();
    for turn in 0..4 {
        let request = app
            .presenter()
            .conversation
            .reply(CharacterId::Crazy, format!("{PROMPT} turn {turn}"))
            .unwrap();
        let id = request.id().to_string();
        assert!(
            !request_ids.contains(&id),
            "reused request ID for turn {turn}"
        );
        request_ids.push(id);
        let mut updates = request.observe();
        let terminal = timeout(Duration::from_secs(8), async {
            while let Some(snapshot) = updates.next().await.unwrap() {
                if snapshot.state.is_terminal() {
                    return snapshot.state.clone();
                }
            }
            panic!("missing terminal state");
        })
        .await
        .unwrap();
        match (turn, terminal) {
            (
                0,
                RequestState::Finished(RequestOutcome::TextGenerationFailed(
                    GenerationError::Http(400),
                )),
            ) => {}
            (
                1 | 2,
                RequestState::Finished(RequestOutcome::TextGenerationFailed(
                    GenerationError::Response(_),
                )),
            ) => {}
            (3, RequestState::Finished(RequestOutcome::Success(response))) => {
                assert_eq!(&*response.text, "stream response");
            }
            _ => panic!("unexpected terminal state for fixture turn {turn}"),
        }
    }
    app.shutdown().await.unwrap();
    server.await.unwrap();

    let log = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
    for (name, value) in [
        ("credential", KEY),
        ("endpoint", authority.as_str()),
        ("prompt", PROMPT),
        ("HTTP body", HTTP_BODY),
        ("SSE body", SSE_BODY),
        ("invalid answer JSON", ANSWER_BODY),
        ("reasoning", "private thought"),
        ("answer", "stream response"),
    ] {
        assert!(!log.contains(value), "session log leaked fixture {name}");
    }

    let attempts: Vec<_> = log
        .lines()
        .filter(|line| line.contains("neuromita::diagnostics::attempt: "))
        .map(|line| {
            let (message, request_id) = line
                .rsplit_once(" request_id=")
                .expect("attempt log must end with a request ID");
            let event = Attempt::parse(message).expect("invalid attempt JSON before request ID");
            assert_eq!(event.provider, "OpenAI");
            assert_eq!(event.model, "stream-log-fixture");
            (
                request_id,
                event.number,
                event.result,
                event.http_status,
                event.detail,
                event.retry_ms.is_some(),
            )
        })
        .collect();
    assert_eq!(
        attempts,
        [
            (
                request_ids[0].as_str(),
                1,
                ResultKind::Http(400),
                Some(400),
                None,
                false,
            ),
            (
                request_ids[1].as_str(),
                1,
                ResultKind::InvalidResponse,
                Some(200),
                Some(ProviderFailureDetail::InvalidStream),
                false,
            ),
            (
                request_ids[2].as_str(),
                1,
                ResultKind::InvalidResponse,
                Some(200),
                Some(ProviderFailureDetail::InvalidAnswerJson),
                false,
            ),
            (
                request_ids[3].as_str(),
                1,
                ResultKind::Http(503),
                None,
                None,
                true,
            ),
            (
                request_ids[3].as_str(),
                2,
                ResultKind::Success,
                None,
                None,
                false,
            ),
        ]
    );
    let failures: Vec<_> = log
        .lines()
        .filter_map(|line| {
            let (_, event) = line.split_once("neuromita::diagnostics::generation: ")?;
            let (_, fields) = event.split_once("text generation failed ")?;
            Some(fields)
        })
        .collect();
    assert_eq!(failures.len(), 3);
    for (fields, id) in failures.iter().zip(&request_ids) {
        let expected = format!("request_id={id}");
        assert!(
            fields
                .split_whitespace()
                .any(|field| field == expected.as_str())
        );
    }
    assert!(failures[0].contains("stage=ProviderHttp") && failures[0].contains("http_status=400"));
    for failure in &failures[1..] {
        assert!(failure.contains("stage=ProviderResponseMalformed"));
        assert!(failure.contains("http_status=200"));
    }
}

#[tokio::test]
async fn cancelling_stream_discards_partial_and_no_response_is_accepted() {
    run_stream(Some(OpenAiProtocol::Compatible), false, false, true, false).await;
}

#[tokio::test]
async fn total_request_deadline_stops_stalled_stream() {
    run_stream(Some(OpenAiProtocol::Compatible), false, false, false, true).await;
}

#[tokio::test]
async fn retry_sleep_respects_cancellation_and_the_original_request_deadline() {
    use neuromita::settings::{AppSettings, DialogueRetries, SettingsSource};
    let _guard = APPLICATION.lock().await;
    for cancel in [true, false] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/", listener.local_addr().unwrap());
        let deadline = if cancel { 5000 } else { 600 };
        let template = GeminiTemplate::new(
            &endpoint,
            "stream-fixture",
            "fixture-key",
            GenerationSettings::new(0.2, 256, Duration::from_millis(deadline)).unwrap(),
        )
        .unwrap()
        .with_options(GeminiRequestOptions {
            stream: true,
            max_retries: 0,
            ..Default::default()
        })
        .unwrap();
        let provider = Arc::new(GeminiProvider::new().unwrap()) as Arc<dyn GenerationProvider>;
        let mut config = ApplicationConfig::minimal(
            GenerationPreset::new(ProviderTemplate::Gemini(template)),
            ResponseGenerator::new([provider]).unwrap(),
            limits(),
            "127.0.0.1:0".parse().unwrap(),
        );
        let mut settings = AppSettings::initial_profile();
        settings.dialogue.retries = DialogueRetries {
            attempts: 4,
            fixed_delay: true,
            delay_ms: 1500,
            max_delay_ms: 1500,
        };
        config.settings.source = SettingsSource::initial(settings);
        let app = ApplicationLifecycle::start(config).await.unwrap();
        let request = app
            .presenter()
            .conversation
            .reply(CharacterId::Crazy, "hello".into())
            .unwrap();
        let mut updates = request.observe();
        let (socket, _) = timeout(Duration::from_secs(5), listener.accept())
            .await
            .unwrap()
            .unwrap();
        let mut stream = BufReader::new(socket);
        read_request(&mut stream).await;
        stream.get_mut().write_all(
            b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        ).await.unwrap();
        drop(stream);
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(
            !request.snapshot().state.is_terminal(),
            "request skipped configured retry wait"
        );
        if cancel {
            request.cancel();
        }
        let terminal = timeout(Duration::from_millis(1000), async {
            while let Some(snapshot) = updates.next().await.unwrap() {
                assert!(snapshot.streamed_text.is_none() && snapshot.streamed_json.is_none());
                if snapshot.state.is_terminal() {
                    return snapshot.state.clone();
                }
            }
            panic!("missing terminal state");
        })
        .await
        .expect("retry delay overran cancellation or the original deadline");
        match terminal {
            RequestState::Cancelled if cancel => {}
            RequestState::Finished(RequestOutcome::TextGenerationFailed(_)) if !cancel => {}
            other => panic!("unexpected terminal state {other:?}"),
        }
        assert!(
            timeout(Duration::from_millis(1650), listener.accept())
                .await
                .is_err(),
            "a delayed request was sent after the turn ended"
        );
        app.shutdown().await.unwrap();
    }
}
