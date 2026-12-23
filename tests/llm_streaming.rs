use neuromita::{
    app::{ApplicationConfig, ApplicationLifecycle, RuntimeLimits},
    character::CharacterId,
    generation::{
        GenerationPreset, GenerationProvider, ProviderTemplate, ResponseGenerator,
        gemini::{GeminiProvider, GeminiRequestOptions, GeminiTemplate, GenerationSettings},
        openai::{OpenAiPresetDefinition, OpenAiProtocol, OpenAiProvider, OpenAiTemplate},
    },
    request::{RequestOutcome, RequestState},
};
use serde_json::{Value, json};
use std::{num::NonZeroUsize, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    time::timeout,
};

static APPLICATION: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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
