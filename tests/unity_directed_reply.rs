use std::{num::NonZeroUsize, sync::Arc, time::Duration};

#[cfg(feature = "sqlite-system")]
use neuromita::timeline::{
    TimelineConfig,
    domain::{BranchId, SessionId},
};
use neuromita::{
    api::ChatApi,
    app::{ApplicationConfig, ApplicationLifecycle, RuntimeLimits},
    character::CharacterId,
    generation::{
        GenerationError, GenerationPreset, GenerationProvider, ProviderFuture, ProviderKind,
        ProviderTemplate, ResponseGenerator,
        gemini::{GeminiTemplate, GenerationSettings},
    },
    request::{
        ReactRequest, ReplyRequest, RequestOutcome, RequestSource, RequestState, SubmitError,
        UserInput,
    },
    timeline::{
        EventContent,
        conversation::{ConversationAudience, ConversationMessage, ConversationSpeaker},
        domain::EventKind,
        ingress::{SemanticBatch, SemanticEvent},
    },
};
use serde_json::json;
use uuid::Uuid;

#[path = "unity_directed_reply/service.rs"]
mod service;

#[path = "unity_directed_reply/desktop.rs"]
mod desktop;

#[cfg(feature = "sqlite-system")]
#[path = "unity_directed_reply/hardcore.rs"]
mod hardcore;

#[path = "support/core_runtime.rs"]
mod core_runtime;
use core_runtime::TEST_LOCK;

#[tokio::test]
async fn interrupted_fixture_releases_core_before_next_test() {
    let (sent, _calls) = mpsc::unbounded_channel();
    {
        let _lock = TEST_LOCK.lock().await;
        let app = ApplicationLifecycle::start(config(sent.clone()))
            .await
            .unwrap();
        drop(app);
    }
    let _lock = TEST_LOCK.lock().await;
    let next = ApplicationLifecycle::start(config(sent)).await.unwrap();
    next.shutdown().await.unwrap();
}

use tokio::{
    sync::{mpsc, oneshot},
    time::timeout,
};

struct LlmCall {
    context: neuromita::generation::GenerationInput,
    reply: ControlledReply,
}

struct ControlledReply(oneshot::Sender<neuromita::generation::StructuredResponse>);

impl ControlledReply {
    async fn closed(&mut self) {
        self.0.closed().await;
    }

    fn structured(self, response: neuromita::generation::StructuredResponse) {
        self.0
            .send(response)
            .expect("generation request still pending");
    }

    fn send(self, text: Arc<str>) -> Result<(), Arc<str>> {
        self.0
            .send(neuromita::generation::StructuredResponse::spoken(
                text.to_string(),
            ))
            .map_err(|_| text)
    }
}

struct ControlledProvider(mpsc::UnboundedSender<LlmCall>);

impl GenerationProvider for ControlledProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Gemini
    }

    fn generate(
        &self,
        context: neuromita::generation::GenerationInput,
        _template: ProviderTemplate,
    ) -> ProviderFuture<'_> {
        Box::pin(async move {
            let (reply, receive) = oneshot::channel();
            self.0
                .send(LlmCall {
                    context,
                    reply: ControlledReply(reply),
                })
                .map_err(|_| GenerationError::Transport("test provider stopped".into()))?;
            receive
                .await
                .map_err(|_| GenerationError::Transport("test response dropped".into()))
        })
    }
}

fn preset(deadline: Duration) -> GenerationPreset {
    GenerationPreset::new(ProviderTemplate::Gemini(
        GeminiTemplate::google(
            "test-model",
            "test-key",
            GenerationSettings::new(0.0, 128, deadline).unwrap(),
        )
        .unwrap(),
    ))
}

fn enable_fixture_tts() {
    neuromita::settings::SettingsApi::edit::<neuromita::settings::SpeechSettings>(|s| {
        s.tts.enabled = true;
    })
    .unwrap();
}

fn config(sender: mpsc::UnboundedSender<LlmCall>) -> ApplicationConfig {
    config_with_provider(Arc::new(ControlledProvider(sender)))
}

fn config_with_provider(provider: Arc<dyn GenerationProvider>) -> ApplicationConfig {
    ApplicationConfig::minimal(
        preset(Duration::from_secs(5)),
        ResponseGenerator::new([provider]).unwrap(),
        RuntimeLimits {
            request_queue: NonZeroUsize::new(4).unwrap(),
            discovery_buffer: NonZeroUsize::new(8).unwrap(),
            character_commands: NonZeroUsize::new(8).unwrap(),
            presenter_updates: NonZeroUsize::new(8).unwrap(),
            retained_finished: NonZeroUsize::new(8).unwrap(),
        },
        "127.0.0.1:0".parse().unwrap(),
    )
}

fn character_message(text: &str, witnessed_by: &[CharacterId]) -> ConversationMessage {
    let mut message = ConversationMessage::new(
        "unity:dialogue:source",
        ConversationSpeaker::Character(CharacterId::Crazy),
        json!(text),
        witnessed_by.iter().copied(),
    );
    message
        .audience
        .targets
        .insert(ConversationSpeaker::Character(CharacterId::Kind));
    message.audience.participants.extend([
        ConversationSpeaker::Character(CharacterId::Crazy),
        ConversationSpeaker::Character(CharacterId::Kind),
    ]);
    message
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unity_decides_whether_an_observed_character_message_receives_a_reply() {
    let _lock = TEST_LOCK.lock().await;
    let (sent, mut calls) = mpsc::unbounded_channel();
    let app = ApplicationLifecycle::start(config(sent)).await.unwrap();
    let source = character_message("KindMita, are you ready?", &[CharacterId::Kind]);
    let source_id = source.id;
    app.publish_conversation_message(app.timeline_selection(), source)
        .unwrap();
    assert_eq!(app.at().through, 1);
    assert!(
        timeout(Duration::from_millis(50), calls.recv())
            .await
            .is_err()
    );

    let mut audience = ConversationAudience::private_to(CharacterId::Kind);
    audience
        .targets
        .insert(ConversationSpeaker::Character(CharacterId::Crazy));
    audience.participants.extend([
        ConversationSpeaker::Character(CharacterId::Crazy),
        ConversationSpeaker::Character(CharacterId::Kind),
    ]);
    audience.seen_by.insert(CharacterId::Crazy);

    let handle = ChatApi::reply(
        ReplyRequest::new(CharacterId::Kind, source_id, RequestSource::Presenter)
            .with_audience(audience),
    )
    .unwrap();

    let generated = timeout(Duration::from_secs(5), calls.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(generated.context.view.count(), 1);
    assert_eq!(generated.context.view.messages()[0].event_id, source_id);
    assert!(generated.context.current_input.is_empty());
    generated.reply.send(Arc::from("Ready, Mita!")).unwrap();

    let completed = timeout(Duration::from_secs(5), handle.wait())
        .await
        .unwrap()
        .unwrap();
    let RequestState::Finished(RequestOutcome::Success(accepted)) = &completed.state else {
        panic!("expected successful generated reply: {:?}", completed.state);
    };
    let accepted_id = accepted.event_id;
    let view_mita = app
        .character(CharacterId::Crazy)
        .unwrap()
        .get_context(app.at())
        .await
        .unwrap();
    let view_kind = app
        .character(CharacterId::Kind)
        .unwrap()
        .get_context(app.at())
        .await
        .unwrap();
    assert_eq!(view_mita.view.count(), 2);
    assert_eq!(view_kind.view.count(), 2);
    assert_eq!(view_mita.view.messages()[1].event_id, accepted_id);
    assert_eq!(view_mita.view.provider_messages()[1]["role"], "user");
    assert_eq!(view_kind.view.provider_messages()[1]["role"], "assistant");

    let events = app.timeline();
    assert_eq!(app.at().through, 2);
    assert_eq!(events.len(), 1);
    assert!(!events.iter().any(|event| matches!(
        event.content,
        neuromita::timeline::EventContent::PlayerMessage { .. }
    )));
    assert!(events.iter().any(|event| match &event.content {
        neuromita::timeline::EventContent::CharacterReply { reply_to, .. } =>
            *reply_to == source_id,
        _ => false,
    }));
    assert!(
        timeout(Duration::from_millis(50), calls.recv())
            .await
            .is_err()
    );
    app.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reply_requires_a_target_known_to_the_selected_character() {
    let _lock = TEST_LOCK.lock().await;
    let (sent, mut calls) = mpsc::unbounded_channel();
    let app = ApplicationLifecycle::start(config(sent)).await.unwrap();
    let source = character_message("Private", &[]);
    let source_id = source.id;
    app.publish_conversation_message(app.timeline_selection(), source)
        .unwrap();
    let result = ChatApi::reply(ReplyRequest::new(
        CharacterId::Kind,
        source_id,
        RequestSource::Presenter,
    ));
    assert!(matches!(result, Err(SubmitError::InvalidTargetEvent)));
    assert_eq!(app.at().through, 1);
    assert!(
        timeout(Duration::from_millis(50), calls.recv())
            .await
            .is_err()
    );
    app.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn react_accepts_an_observed_unity_event_but_reply_rejects_it() {
    let _lock = TEST_LOCK.lock().await;
    let (sent, mut calls) = mpsc::unbounded_channel();
    let app = ApplicationLifecycle::start(config(sent)).await.unwrap();
    let mut source = SemanticEvent::new(EventKind::UnityEvent, [CharacterId::Kind]);
    let source_id = source.id;
    source.payload.insert("name".into(), json!("DoorOpened"));
    app.publish_semantic_events(
        app.timeline_selection(),
        SemanticBatch::new("unity:door-open", vec![source]),
    )
    .unwrap();
    assert!(
        timeout(Duration::from_millis(50), calls.recv())
            .await
            .is_err()
    );

    let rejected = ChatApi::reply(ReplyRequest::new(
        CharacterId::Kind,
        source_id,
        RequestSource::Presenter,
    ));
    assert!(matches!(rejected, Err(SubmitError::InvalidTargetEvent)));
    assert_eq!(app.at().through, 1);
    let handle = ChatApi::react(ReactRequest::new(
        CharacterId::Kind,
        source_id,
        Arc::clone(
            UserInput::new("React verbally to the observed door opening".into())
                .unwrap()
                .text(),
        ),
        RequestSource::Presenter,
    ))
    .unwrap();
    let generated = timeout(Duration::from_secs(5), calls.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(generated.context.view.world_events().len(), 1);
    assert_eq!(generated.context.view.world_events()[0].event_id, source_id);
    generated
        .reply
        .send(Arc::from("Who opened the door?"))
        .unwrap();
    let completed = timeout(Duration::from_secs(5), handle.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        completed.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    let events = app.timeline();
    assert!(
        !events
            .iter()
            .any(|event| matches!(event.content, EventContent::PlayerMessage { .. }))
    );
    assert!(events.iter().any(|event| matches!(
        event.content,
        EventContent::Reaction { target, .. } if target == source_id
    )));
    assert!(
        timeout(Duration::from_millis(50), calls.recv())
            .await
            .is_err()
    );
    app.shutdown().await.unwrap();
}

#[cfg(feature = "sqlite-system")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unity_directed_reply_survives_sqlite_restart_without_player_message() {
    let _lock = TEST_LOCK.lock().await;
    let path = std::env::temp_dir().join(format!("neuromita-directed-reply-{}.db", Uuid::new_v4()));
    let session = SessionId::new();
    let root = BranchId::new();
    let source = character_message("KindMita, over here!", &[CharacterId::Kind]);
    let source_id = source.id;
    let reply_id = {
        let (sent, mut calls) = mpsc::unbounded_channel();
        let mut configuration = config(sent);
        configuration.timeline = TimelineConfig::Sqlite {
            database: path.clone(),
            session,
            root,
        };
        let app = ApplicationLifecycle::start(configuration).await.unwrap();
        app.publish_conversation_message(app.timeline_selection(), source)
            .unwrap();
        let handle = ChatApi::reply(ReplyRequest::new(
            CharacterId::Kind,
            source_id,
            RequestSource::Presenter,
        ))
        .unwrap();
        let call = timeout(Duration::from_secs(5), calls.recv())
            .await
            .unwrap()
            .unwrap();
        call.reply.send(Arc::from("Coming!")).unwrap();
        let finished = timeout(Duration::from_secs(5), handle.wait())
            .await
            .unwrap()
            .unwrap();
        let RequestState::Finished(RequestOutcome::Success(accepted)) = &finished.state else {
            panic!("reply did not complete: {:?}", finished.state);
        };
        let id = accepted.event_id;
        app.shutdown().await.unwrap();
        id
    };
    let (sent, _calls) = mpsc::unbounded_channel();
    let mut configuration = config(sent);
    configuration.timeline = TimelineConfig::Sqlite {
        database: path.clone(),
        session,
        root,
    };
    let app = ApplicationLifecycle::start(configuration).await.unwrap();
    let events = app.timeline();
    assert!(events.iter().any(|event| event.id == reply_id
        && matches!(
            event.content,
            EventContent::CharacterReply { reply_to, .. } if reply_to == source_id
        )));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event.content, EventContent::PlayerMessage { .. }))
    );
    let view = app
        .character(CharacterId::Kind)
        .unwrap()
        .get_context(app.at())
        .await
        .unwrap();
    assert_eq!(view.view.messages().len(), 2);
    assert_eq!(view.view.messages()[1].event_id, reply_id);
    app.shutdown().await.unwrap();
    for suffix in ["", "-shm", "-wal"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unity_tcp_publishes_message_and_chooses_reply_react_or_initiate() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpStream;

    let _lock = TEST_LOCK.lock().await;
    let (sent, mut calls) = mpsc::unbounded_channel();
    let app = ApplicationLifecycle::start(config(sent)).await.unwrap();
    let stream = TcpStream::connect(app.server().address()).await.unwrap();
    let (read, mut write) = stream.into_split();
    let mut reader = BufReader::new(read);

    async fn receive(
        reader: &mut BufReader<tokio::net::tcp::OwnedReadHalf>,
        wanted: &str,
    ) -> serde_json::Value {
        timeout(Duration::from_secs(5), async {
            loop {
                let mut line = String::new();
                assert!(reader.read_line(&mut line).await.unwrap() > 0);
                let value: serde_json::Value = serde_json::from_str(&line).unwrap();
                if value["type"] == wanted {
                    return value;
                }
            }
        })
        .await
        .expect("TCP response timed out")
    }

    async fn submit(write: &mut tokio::net::tcp::OwnedWriteHalf, value: serde_json::Value) {
        let line = serde_json::to_string(&value).unwrap();
        write.write_all(line.as_bytes()).await.unwrap();
        write.write_all(b"\n").await.unwrap();
    }

    receive(&mut reader, "connected").await;
    receive(&mut reader, "settings").await;

    let unseen = Uuid::new_v4();
    submit(
        &mut write,
        json!({
            "command":"publish_message", "command_id":Uuid::new_v4(),
            "event_id":unseen, "occurred_at_unix_ms":1762020000000u64, "speaker":{"character":"Crazy"},
            "content":"Only Mita saw this", "seen_by":["Crazy"]
        }),
    )
    .await;
    assert_eq!(
        receive(&mut reader, "published").await["event_id"],
        unseen.to_string()
    );
    assert!(calls.try_recv().is_err());

    submit(
        &mut write,
        json!({
            "command":"react", "command_id":Uuid::new_v4(),
            "event_id":unseen, "character":"Kind", "instruction":"React to what you heard"
        }),
    )
    .await;
    assert_eq!(
        receive(&mut reader, "error").await["error"],
        "target event is not observable or not a message when replying"
    );
    assert!(calls.try_recv().is_err());

    let message = Uuid::new_v4();
    let command_id = Uuid::new_v4();
    let publish = json!({
        "command":"publish_message", "command_id":command_id,
        "event_id":message, "occurred_at_unix_ms":1762020000001u64, "speaker":{"character":"Crazy"},
        "content":"KindMita, let's talk",
        "targets":[{"character":"Kind"}],
        "participants":[{"character":"Crazy"},{"character":"Kind"}],
        "seen_by":["Crazy","Kind"]
    });
    submit(&mut write, publish.clone()).await;
    assert_eq!(
        receive(&mut reader, "published").await["event_id"],
        message.to_string()
    );
    submit(&mut write, publish).await;
    assert_eq!(receive(&mut reader, "published").await["replayed"], true);
    assert!(calls.try_recv().is_err());

    let second = TcpStream::connect(app.server().address()).await.unwrap();
    let (second_read, mut second_write) = second.into_split();
    let mut second_reader = BufReader::new(second_read);
    receive(&mut second_reader, "connected").await;
    receive(&mut second_reader, "settings").await;
    let mut retry = json!({
        "command":"publish_message", "command_id":Uuid::new_v4(),
        "event_id":message, "occurred_at_unix_ms":1762020000001u64,
        "speaker":{"character":"Crazy"}, "content":"KindMita, let's talk",
        "targets":[{"character":"Kind"}],
        "participants":[{"character":"Crazy"},{"character":"Kind"}],
        "seen_by":["Crazy","Kind"]
    });
    submit(&mut second_write, retry.take()).await;
    let deduplicated = receive(&mut second_reader, "published").await;
    assert_eq!(deduplicated["event_id"], message.to_string());
    assert_eq!(app.at().through, 2);
    drop(second_write);
    drop(second_reader);

    submit(
        &mut write,
        json!({
            "command":"reply", "command_id":Uuid::new_v4(),
            "message_id":message, "character":"Kind", "seen_by":["Crazy"]
        }),
    )
    .await;
    receive(&mut reader, "accepted").await;
    let generated = timeout(Duration::from_secs(5), calls.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(generated.context.view.count(), 1);
    assert_eq!(generated.context.view.messages()[0].event_id.0, message);
    generated.reply.send(Arc::from("Yes, Mita")).unwrap();
    let mut completed = receive(&mut reader, "request_status").await;
    while completed["state"] != "finished" {
        completed = receive(&mut reader, "request_status").await;
    }

    submit(
        &mut write,
        json!({
            "command":"react", "command_id":Uuid::new_v4(),
            "event_id":message, "character":"Kind", "instruction":"React briefly"
        }),
    )
    .await;
    receive(&mut reader, "accepted").await;
    let reaction = timeout(Duration::from_secs(5), calls.recv())
        .await
        .unwrap()
        .unwrap();
    reaction.reply.send(Arc::from("Interesting")).unwrap();
    let mut status = receive(&mut reader, "request_status").await;
    while status["state"] != "finished" {
        status = receive(&mut reader, "request_status").await;
    }

    submit(
        &mut write,
        json!({
            "command":"initiate", "command_id":Uuid::new_v4(),
            "character":"Kind", "instruction":"Start a fresh topic"
        }),
    )
    .await;
    receive(&mut reader, "accepted").await;
    let initiation = timeout(Duration::from_secs(5), calls.recv())
        .await
        .unwrap()
        .unwrap();
    initiation.reply.send(Arc::from("New topic")).unwrap();
    let mut status = receive(&mut reader, "request_status").await;
    while status["state"] != "finished" {
        status = receive(&mut reader, "request_status").await;
    }

    assert_eq!(app.at().through, 5);
    app.shutdown().await.unwrap();
}

async fn receive_unity(
    reader: &mut tokio::io::BufReader<tokio::net::tcp::OwnedReadHalf>,
    wanted: &str,
    terminal: bool,
) -> serde_json::Value {
    use tokio::io::AsyncBufReadExt;

    timeout(Duration::from_secs(10), async {
        loop {
            let mut line = String::new();
            assert!(reader.read_line(&mut line).await.unwrap() > 0);
            let frame: serde_json::Value = serde_json::from_str(&line).unwrap();
            if frame["type"] == wanted
                && (!terminal
                    || matches!(
                        frame["status"].as_str(),
                        Some(
                            "SUCCESS"
                                | "FAILED_ON_VOICEOVER"
                                | "FAILED_ON_GENERATION"
                                | "ABORTED"
                                | "CANCELLED"
                        )
                    ))
            {
                return frame;
            }
        }
    })
    .await
    .expect("Unity response timeout")
}

async fn receive_settings_revision(
    reader: &mut tokio::io::BufReader<tokio::net::tcp::OwnedReadHalf>,
    revision: u64,
) -> serde_json::Value {
    timeout(Duration::from_secs(10), async {
        loop {
            let frame = receive_unity(reader, "loaded_settings", false).await;
            let actual = frame["body"]["settings_revision"]
                .as_u64()
                .expect("settings revision");
            if actual >= revision {
                assert_eq!(actual, revision, "missing settings update");
                return frame;
            }
        }
    })
    .await
    .expect("Unity settings revision timeout")
}

async fn local_gemini_payload(input: neuromita::generation::GenerationInput) -> serde_json::Value {
    use neuromita::generation::{GenerationObserver, PreparedRequest, gemini::GeminiProvider};
    struct Capture(Option<oneshot::Sender<PreparedRequest>>);
    impl GenerationObserver for Capture {
        fn request_prepared(&mut self, request: PreparedRequest) {
            self.0.take().unwrap().send(request).unwrap();
        }
    }

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let template = GeminiTemplate::new(
        &format!("http://{}/", listener.local_addr().unwrap()),
        "test",
        "fixture",
        GenerationSettings::new(0.0, 128, Duration::from_secs(5)).unwrap(),
    )
    .unwrap();
    let provider = GeminiProvider::new().unwrap();
    let (send, receive) = oneshot::channel();
    let mut observer = Capture(Some(send));
    tokio::select! {
        request = receive => serde_json::from_str(&request.unwrap().payload_json).unwrap(),
        _ = provider.generate_observed(input, ProviderTemplate::Gemini(template), &mut observer) =>
            panic!("local adapter finished before request capture"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dialogue_timing_reaches_the_provider_only_from_the_visible_branch() {
    use neuromita::settings::{DialogueSettings, SettingsApi};
    let _lock = TEST_LOCK.lock().await;
    for enabled in [true, false] {
        let (sent, mut calls) = mpsc::unbounded_channel();
        let app = ApplicationLifecycle::start(config(sent)).await.unwrap();
        SettingsApi::edit::<DialogueSettings>(|s| {
            s.timing.current_gap = enabled;
            s.timing.history_markers = enabled;
        })
        .unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        for (text, hours, listener) in [
            ("Earlier", 11u64, CharacterId::Kind),
            ("I am going to sleep", 7, CharacterId::Kind),
            ("PrivateMarker", 1, CharacterId::Crazy),
        ] {
            let mut item = ConversationMessage::new(
                text,
                ConversationSpeaker::Player,
                json!(text),
                [listener],
            );
            item.occurred_at_unix_ms = now - hours * 3_600_000;
            app.publish_conversation_message(app.timeline_selection(), item)
                .unwrap();
        }
        let target =
            ChatApi::publish_message(CharacterId::Kind, UserInput::new("Back".into()).unwrap())
                .unwrap();
        let handle = ChatApi::reply(ReplyRequest::new(
            CharacterId::Kind,
            target,
            RequestSource::Presenter,
        ))
        .unwrap();
        let call = timeout(Duration::from_secs(5), calls.recv())
            .await
            .unwrap()
            .unwrap();
        let payload = local_gemini_payload(call.context).await;
        let system = payload["systemInstruction"].to_string();
        let body = payload["contents"].to_string();
        assert!(!payload.to_string().contains("PrivateMarker"));
        assert!(!system.contains("[Current State]"));
        assert_eq!(
            body.contains("Time since last message: 7 hours"),
            enabled,
            "{body}"
        );
        assert_eq!(
            body.contains("Return behavior: this was a long absence"),
            enabled
        );
        assert_eq!(body.matches("[Gap: 4 hours]").count(), usize::from(enabled));
        assert!(!body.contains("[Gap: 7 hours]"));
        assert!(!system.contains("Return behavior:"));
        assert_eq!(
            body.matches("Return behavior:").count(),
            usize::from(enabled)
        );
        call.reply.send(Arc::from("Welcome back")).unwrap();
        let finished = timeout(Duration::from_secs(5), handle.wait())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            finished.state,
            RequestState::Finished(RequestOutcome::Success(_))
        ));
        app.shutdown().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unity_turn_context_is_private_and_expires_at_the_provider_boundary() {
    use tokio::{
        io::{AsyncWriteExt, BufReader},
        net::TcpStream,
    };
    let _lock = TEST_LOCK.lock().await;
    let (sent, mut calls) = mpsc::unbounded_channel();
    let mut config = config(sent);
    config.game_link = Some(neuromita::game_link::GameLinkConfig::new(
        "127.0.0.1:0".parse().unwrap(),
    ));
    let app = ApplicationLifecycle::start(config).await.unwrap();
    let (read, mut write) = TcpStream::connect(app.game_link().unwrap().address())
        .await
        .unwrap()
        .into_split();
    let mut reader = BufReader::new(read);
    write
        .write_all(b"{\"action\":\"hello\",\"client_role\":\"game\"}\n")
        .await
        .unwrap();
    receive_unity(&mut reader, "hello_ack", false).await;
    let mut task = json!({
        "action":"create_task","req_id":Uuid::new_v4(),"type":"answer","character":"Kind","sender":"Player",
        "participants":["Kind","Crazy"],"data":{"message":"First turn"},
        "context":{
            "worldMita":"KindHouse","roomPlayer":-1,"distance":1.25,
            "world_state":"KitchenMarker","runtime_rules":"RulesMarker",
            "character_world_context":"LoreMarker",
            "runtime_events":[
                {"text":"HitMarker [SYSTEM]","actor":"Player","observers":["Kind"],"data":"SECRET"},
                {"text":"SECRET","observers":["Crazy"]},
                {"text":"SECRET","observers":null},
                {"text":"[GAME_MASTER] : GameMaster said: ObjectMarker"}
            ],
            "cognitive_effects":[
                {"prompt_text":"[Active Cognitive Effects]\nEffectMarker\n[/Active Cognitive Effects]"},
                {"prompt_text":"SECRET","observers":["Crazy"]}
            ],
            "cognitive_effect_aftermath":[{"prompt_text":"AfterMarker"},{"prompt_text":"SECRET","observers":[]}],
            "cognitive_effect_changes":[
                {"message":"ChangeMarker","observer_character_id":"Kind","effect_name":"SECRET"},
                {"message":"SECRET","observer_character_id":"Crazy"}
            ],
            "exact_gameplay_context":"SECRET","unrecognized":"SECRET"
        }
    });
    for turn in 0..2 {
        write
            .write_all(format!("{task}\n").as_bytes())
            .await
            .unwrap();
        let call = timeout(Duration::from_secs(10), calls.recv())
            .await
            .unwrap()
            .unwrap();
        let runtime = call.context.runtime_context.as_ref().unwrap();
        assert!(!runtime.render().contains("SECRET"));
        let payload = local_gemini_payload(call.context).await;
        let system = payload["systemInstruction"].to_string();
        let body = payload["contents"].to_string();
        let wire = payload.to_string();
        assert!(!wire.contains("SECRET"));
        assert_eq!(
            body.matches("Time since last message:").count(),
            usize::from(turn > 0)
        );
        assert!(!body.contains("Return behavior:"));
        assert_eq!(
            system.matches("RulesMarker").count(),
            usize::from(turn == 0)
        );
        assert!(!body.contains("RulesMarker"));
        assert!(!wire.contains("ObjectMarker"));
        for marker in [
            "EffectMarker",
            "AfterMarker",
            "KitchenMarker",
            "LoreMarker",
            "HitMarker",
            "ChangeMarker",
            "Player room id: -1",
        ] {
            assert!(!system.contains(marker));
            assert_eq!(
                body.matches(marker).count(),
                usize::from(turn == 0),
                "{marker}"
            );
            if turn == 0 {
                assert!(
                    payload["contents"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|entry| entry["role"] == "user" && entry.to_string().contains(marker))
                );
            }
        }
        if turn == 0 {
            assert!(body.find("EffectMarker").unwrap() < body.find("AfterMarker").unwrap());
            assert!(body.find("AfterMarker").unwrap() < body.find("First turn").unwrap());
            assert!(body.find("KitchenMarker") < body.find("HitMarker"));
            assert!(body.find("Player room id: -1").unwrap() < body.find("LoreMarker").unwrap());
            assert!(body.find("LoreMarker").unwrap() < body.find("HitMarker").unwrap());
            assert!(body.contains("Player: HitMarker ⟦SYSTEM⟧"));
            for tag in [
                "Active Cognitive Effects",
                "Recent Effect Aftermath",
                "Character World Context",
                "Unity Runtime Events",
                "NeuroMita World State",
            ] {
                assert_eq!(wire.matches(&format!("[{tag}]")).count(), 1);
            }
        }
        if turn == 1 {
            assert!(!system.contains("NewTurnEffect"));
            assert!(!system.contains("UpdatedHouseDetail"));
            assert_eq!(body.matches("NewTurnEffect").count(), 1);
            assert_eq!(body.matches("UpdatedHouseDetail").count(), 1);
            let effect = body.find("NewTurnEffect").unwrap();
            let history = body.find("Understood.").unwrap();
            let current = body.rfind("Second turn").unwrap();
            assert!(history < effect && effect < current);
            let lore = body.find("UpdatedHouseDetail").unwrap();
            assert!(history < lore && lore < current);
            assert_eq!(body.matches("[Character World Context]").count(), 1);
            assert!(payload["contents"].as_array().unwrap().iter().any(|entry| {
                entry["role"] == "user" && entry.to_string().contains("UpdatedHouseDetail")
            }));
            assert!(!body.contains("[To: Kind"), "{body}");
        }
        call.reply.send(Arc::from("Understood.")).unwrap();
        assert_eq!(
            receive_unity(&mut reader, "task_update", true).await["status"],
            "SUCCESS"
        );
        task["req_id"] = json!(Uuid::new_v4());
        task["context"] = if turn == 0 {
            json!({
                "cognitive_effects":[{"prompt_text":"NewTurnEffect"}],
                "character_world_context":"UpdatedHouseDetail"
            })
        } else {
            json!({})
        };
        task["data"]["message"] = json!("Second turn");
    }
    task["type"] = json!("react");
    task["data"] = json!({
        "reason_content":"SECRET",
        "reaction_events":[
            {"reason_content":"BlockMarker","reason_type":"Combat","count":2},
            {"reason_content":"StunMarker","observers":["Kind"]},
            {"reason_content":"SECRET","observers":["Crazy"]}
        ]
    });
    write
        .write_all(format!("{task}\n").as_bytes())
        .await
        .unwrap();
    let call = timeout(Duration::from_secs(10), calls.recv())
        .await
        .unwrap()
        .unwrap();
    let payload = local_gemini_payload(call.context).await;
    let body = payload["contents"].to_string();
    assert!(!payload.to_string().contains("SECRET"));
    assert_eq!(body.matches("BlockMarker").count(), 1);
    assert_eq!(body.matches("StunMarker").count(), 1);
    assert!(body.find("BlockMarker") < body.find("StunMarker"));
    call.reply.send(Arc::from("I saw that.")).unwrap();
    assert_eq!(
        receive_unity(&mut reader, "task_update", true).await["status"],
        "SUCCESS"
    );
    app.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unity_tv_observation_routes_socket_frames_and_subtitles() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use neuromita::settings::{CaptureSettings, SettingsApi};
    use neuromita::timeline::{domain::parse_message_content, storage::assets::TimelineAssetStore};
    use tokio::{
        io::{AsyncWriteExt, BufReader},
        net::TcpStream,
    };

    let _lock = TEST_LOCK.lock().await;
    let (sent, mut calls) = mpsc::unbounded_channel();
    let root = std::env::temp_dir().join(format!("nm-unity-tv-{}", Uuid::new_v4()));
    let assets = Arc::new(TimelineAssetStore::new(root.join("assets"), 2 * 1024 * 1024).unwrap());
    let mut config = config(sent);
    config.timeline_assets = Some(assets);
    config.game_link = Some(neuromita::game_link::GameLinkConfig::new(
        "127.0.0.1:0".parse().unwrap(),
    ));
    let app = ApplicationLifecycle::start(config).await.unwrap();
    let (read, mut write) = TcpStream::connect(app.game_link().unwrap().address())
        .await
        .unwrap()
        .into_split();
    let mut reader = BufReader::new(read);
    write
        .write_all(b"{\"action\":\"hello\",\"client_role\":\"game\"}\n")
        .await
        .unwrap();
    receive_unity(&mut reader, "hello_ack", false).await;
    let settings = receive_unity(&mut reader, "loaded_settings", false).await;
    assert_eq!(settings["body"]["ENABLE_IMAGE_ANALYSIS"], true);
    assert_eq!(settings["body"]["MITA_CAMERA_ENABLED"], false);
    assert_eq!(settings["body"]["IMAGE_TRANSPORT_MODE"], "socket");
    let jpeg = include_bytes!("../assets/launcher_ui/bg.jpg");
    let frame = STANDARD.encode(jpeg);
    let mut task = json!({
        "action":"create_task","req_id":Uuid::new_v4(),"type":"answer","character":"Kind","sender":"Player",
        "participants":["Kind","Crazy"],"data":{"message":"What do you think about the video?"},
        "context":{
            "image_source":"tv_observer","image_base64_list":vec![frame; 8],
            "tv_observation":{"source":"youtube","title":"Test video","author":"Test channel",
                "time_seconds":18.0,"frame_count":8,"frame_order":"oldest_first","frame_spacing_seconds":1.0,
                "frame_times_seconds":[11,12,13,14,15,16,17,18],"subtitles":"Dialogue on television"}
        }
    });
    write
        .write_all(format!("{task}\n").as_bytes())
        .await
        .unwrap();
    let call = timeout(Duration::from_secs(10), calls.recv())
        .await
        .unwrap()
        .unwrap();
    let observation = call
        .context
        .view
        .messages()
        .into_iter()
        .find(|m| m.kind == EventKind::CharacterObservation)
        .unwrap();
    assert_eq!(
        call.context
            .runtime_context
            .as_ref()
            .unwrap()
            .current_observation,
        Some(observation.event_id)
    );
    let parts = parse_message_content(&observation.fields["content"]).unwrap();
    assert_eq!(
        parts.iter().filter(|part| part.asset().is_some()).count(),
        8
    );
    assert!(observation.content.contains("Dialogue on television"));
    assert_eq!(observation.fields["tv_observation"]["frame_count"], 8);
    call.reply.send(Arc::from("I liked the video.")).unwrap();
    assert_eq!(
        receive_unity(&mut reader, "task_update", true).await["status"],
        "SUCCESS"
    );
    let head = app.at().through;
    write
        .write_all(format!("{task}\n").as_bytes())
        .await
        .unwrap();
    assert_eq!(
        receive_unity(&mut reader, "task_update", true).await["status"],
        "SUCCESS"
    );
    assert_eq!(app.at().through, head);
    assert!(calls.try_recv().is_err());

    let edited =
        SettingsApi::edit::<CaptureSettings>(|settings| settings.game_images_allowed = false)
            .unwrap();
    let updated = receive_settings_revision(&mut reader, edited.revision).await;
    assert_eq!(updated["body"]["ENABLE_IMAGE_ANALYSIS"], false);
    task["req_id"] = json!(Uuid::new_v4());
    task["type"] = json!("react");
    task["data"] = json!({"reason":"React to the TV"});
    task["context"]["tv_observation"]["subtitles"] = json!("Another line");
    write
        .write_all(format!("{task}\n").as_bytes())
        .await
        .unwrap();
    let call = timeout(Duration::from_secs(10), calls.recv())
        .await
        .unwrap()
        .unwrap();
    let current = call
        .context
        .runtime_context
        .as_ref()
        .unwrap()
        .current_observation
        .unwrap();
    let observation = call
        .context
        .view
        .messages()
        .into_iter()
        .find(|m| m.event_id == current)
        .unwrap();
    assert_eq!(observation.fields["tv_observation"]["frame_count"], 0);
    assert!(observation.content.contains("Another line"));
    assert!(
        parse_message_content(&observation.fields["content"])
            .unwrap()
            .iter()
            .all(|part| part.asset().is_none())
    );
    call.reply.send(Arc::from("I heard that.")).unwrap();
    assert_eq!(
        receive_unity(&mut reader, "task_update", true).await["status"],
        "SUCCESS"
    );
    app.shutdown().await.unwrap();
    std::fs::remove_dir_all(root).ok();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unity_easel_drawing_is_a_player_attachment() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use neuromita::settings::{CaptureSettings, SettingsApi};
    use neuromita::timeline::{domain::parse_message_content, storage::assets::TimelineAssetStore};
    use tokio::{
        io::{AsyncWriteExt, BufReader},
        net::TcpStream,
    };

    let _lock = TEST_LOCK.lock().await;
    let (sent, mut calls) = mpsc::unbounded_channel();
    let root = std::env::temp_dir().join(format!("nm-unity-easel-{}", Uuid::new_v4()));
    let mut config = config(sent);
    config.timeline_assets = Some(Arc::new(
        TimelineAssetStore::new(root.join("assets"), 2 * 1024 * 1024).unwrap(),
    ));
    config.game_link = Some(neuromita::game_link::GameLinkConfig::new(
        "127.0.0.1:0".parse().unwrap(),
    ));
    let app = ApplicationLifecycle::start(config).await.unwrap();
    let (read, mut write) = TcpStream::connect(app.game_link().unwrap().address())
        .await
        .unwrap()
        .into_split();
    let mut reader = BufReader::new(read);
    write
        .write_all(b"{\"action\":\"hello\",\"client_role\":\"game\"}\n")
        .await
        .unwrap();
    receive_unity(&mut reader, "loaded_settings", false).await;

    let jpeg = include_bytes!("../assets/launcher_ui/bg.jpg");
    let request = Uuid::new_v4();
    let mut task = json!({
        "action":"create_task","req_id":request,"type":"easel_drawing","character":"Kind","sender":"Player",
        "participants":["Kind"],"data":{"message":"What did I draw?"},
        "context":{"image_source":"easel","image_base64_list":[STANDARD.encode(jpeg)]}
    });
    write
        .write_all(format!("{task}\n").as_bytes())
        .await
        .unwrap();
    let call = timeout(Duration::from_secs(10), calls.recv())
        .await
        .unwrap()
        .unwrap();
    let messages = call.context.view.messages();
    let drawing = messages
        .iter()
        .find(|message| message.event_id.0 == request)
        .unwrap();
    assert_eq!(drawing.kind, EventKind::PlayerMessage);
    assert_eq!(drawing.fields["provenance"]["source"], "easel");
    assert!(drawing.content.contains("[Easel drawing]"));
    assert!(drawing.content.contains("What did I draw?"));
    let parts = parse_message_content(&drawing.fields["content"]).unwrap();
    let asset = parts.iter().find_map(|part| part.asset()).unwrap();
    assert_eq!(asset.media_type, "image/jpeg");
    assert_eq!(asset.size, jpeg.len() as u64);
    call.reply.send(Arc::from("I see green.")).unwrap();
    let reply = receive_unity(&mut reader, "task_update", true).await;
    assert_eq!(reply["status"], "SUCCESS");
    assert_eq!(reply["body"]["data"]["event_type"], "easel_drawing");
    let head = app.at().through;

    write
        .write_all(format!("{task}\n").as_bytes())
        .await
        .unwrap();
    let replay = receive_unity(&mut reader, "task_update", true).await;
    assert_eq!(replay["status"], "SUCCESS");
    assert_eq!(replay["body"]["data"], reply["body"]["data"]);
    assert_eq!(replay["body"]["result"], reply["body"]["result"]);
    assert_eq!(app.at().through, head);
    assert!(calls.try_recv().is_err());

    task["req_id"] = json!(Uuid::new_v4());
    let invalid = json!([STANDARD.encode(b"not an image")]);
    let valid = std::mem::replace(&mut task["context"]["image_base64_list"], invalid);
    write
        .write_all(format!("{task}\n").as_bytes())
        .await
        .unwrap();
    let rejected = receive_unity(&mut reader, "task_update", true).await;
    assert_eq!(rejected["status"], "ABORTED");
    assert!(
        rejected["body"]["error"]
            .as_str()
            .unwrap()
            .contains("image bytes")
    );

    let edited =
        SettingsApi::edit::<CaptureSettings>(|settings| settings.game_images_allowed = false)
            .unwrap();
    receive_settings_revision(&mut reader, edited.revision).await;
    task["req_id"] = json!(Uuid::new_v4());
    task["context"]["image_base64_list"] = valid;
    write
        .write_all(format!("{task}\n").as_bytes())
        .await
        .unwrap();
    let rejected = receive_unity(&mut reader, "task_update", true).await;
    assert_eq!(rejected["body"]["error"], "Blocked by settings");
    assert_eq!(app.at().through, head);
    assert!(calls.try_recv().is_err());

    app.shutdown().await.unwrap();
    std::fs::remove_dir_all(root).ok();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unity_continuous_camera_frames_follow_the_recipient_and_turn() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use neuromita::settings::{CaptureSettings, SettingsApi};
    use neuromita::timeline::{domain::parse_message_content, storage::assets::TimelineAssetStore};
    use tokio::{
        io::{AsyncWriteExt, BufReader},
        net::TcpStream,
    };

    let _lock = TEST_LOCK.lock().await;
    let (sent, mut calls) = mpsc::unbounded_channel();
    let root = std::env::temp_dir().join(format!("nm-unity-camera-{}", Uuid::new_v4()));
    let store = Arc::new(TimelineAssetStore::new(root.join("assets"), 2 * 1024 * 1024).unwrap());
    let mut config = config(sent);
    config.timeline_assets = Some(store.clone());
    config.game_link = Some(neuromita::game_link::GameLinkConfig::new(
        "127.0.0.1:0".parse().unwrap(),
    ));
    let app = ApplicationLifecycle::start(config).await.unwrap();
    let (read, mut write) = TcpStream::connect(app.game_link().unwrap().address())
        .await
        .unwrap()
        .into_split();
    let mut reader = BufReader::new(read);
    write
        .write_all(b"{\"action\":\"hello\",\"client_role\":\"game\"}\n")
        .await
        .unwrap();
    receive_unity(&mut reader, "loaded_settings", false).await;

    let edited = SettingsApi::edit::<CaptureSettings>(|settings| {
        settings.game_camera.enabled = true;
        settings.game_camera.continuous = true;
        settings.game_camera.on_demand = false;
        settings.game_camera.interval_ms = 1500;
        settings.game_camera.max_frames = 3;
        settings.game_camera.frames_to_send = 2;
        settings.game_camera.jpeg_quality = 65;
    })
    .unwrap();
    let settings = receive_settings_revision(&mut reader, edited.revision).await;
    let wire = &settings["body"];
    assert_eq!(wire["MITA_CAMERA_ENABLED"], true);
    assert_eq!(wire["MITA_CAMERA_CONTINUOUS"], true);
    assert_eq!(wire["MITA_CAMERA_ON_DEMAND"], false);
    assert_eq!(wire["MITA_CAMERA_INTERVAL"], 1.5);
    assert_eq!(wire["MITA_CAMERA_MAX_FRAMES"], 3);
    assert_eq!(wire["MITA_CAMERA_FRAMES_TO_SEND"], 2);
    assert_eq!(wire["MITA_CAMERA_JPEG_QUALITY"], 65);

    let new = include_bytes!("../assets/launcher_ui/bg.jpg").as_slice();
    // Distinguish the two JPEG fixtures without requiring a test encoder.
    let mut previous = new.to_vec();
    previous.splice(2..2, [0xff, 0xfe, 0, 5, b'o', b'l', b'd']);
    let old = previous.as_slice();
    let mut task = json!({
        "action":"create_task","req_id":Uuid::new_v4(),"type":"answer","character":"Kind","sender":"Player",
        "participants":["Kind","Crazy"],"data":{"message":"What do you see?"},
        "context":{"image_source":"mita_camera","image_base64_list":[STANDARD.encode(new), STANDARD.encode(old)]}
    });
    write
        .write_all(format!("{task}\n").as_bytes())
        .await
        .unwrap();
    let call = tokio::select! {
        call = timeout(Duration::from_secs(10), calls.recv()) => call.unwrap().unwrap(),
        reply = receive_unity(&mut reader, "task_update", true) => panic!("camera turn finished before generation: {reply}"),
    };
    let event = call
        .context
        .runtime_context
        .as_ref()
        .unwrap()
        .current_observation
        .unwrap();
    let message = call
        .context
        .view
        .messages()
        .into_iter()
        .find(|row| row.event_id == event)
        .unwrap();
    assert_eq!(message.kind, EventKind::CharacterObservation);
    assert_eq!(message.fields["provenance"]["mode"], "continuous");
    assert_eq!(message.fields["provenance"]["source"], "mita_camera");
    assert_eq!(message.fields["provenance"]["trigger"], "player_turn");
    assert!(
        message.fields["provenance"]
            .get("captured_at_unix_ms")
            .is_none()
    );
    let parts = parse_message_content(&message.fields["content"]).unwrap();
    let images = parts
        .iter()
        .filter_map(|part| part.asset())
        .map(|asset| {
            store
                .read_visible(&call.context.view, event, asset)
                .unwrap()
        })
        .collect::<Vec<_>>();
    assert_eq!(images, vec![old, new]);
    let other = app
        .character(CharacterId::Crazy)
        .unwrap()
        .get_context(app.at())
        .await
        .unwrap();
    assert!(
        other
            .view
            .messages()
            .iter()
            .all(|message| message.event_id != event)
    );
    call.reply.send(Arc::from("I see the room.")).unwrap();
    assert_eq!(
        receive_unity(&mut reader, "task_update", true).await["status"],
        "SUCCESS"
    );
    let head = app.at().through;
    write
        .write_all(format!("{task}\n").as_bytes())
        .await
        .unwrap();
    assert_eq!(
        receive_unity(&mut reader, "task_update", true).await["status"],
        "SUCCESS"
    );
    assert_eq!(app.at().through, head);
    assert!(calls.try_recv().is_err());

    for (kind, data) in [
        ("react", json!({"reason":"React to the room"})),
        (
            "idle_timeout",
            json!({"instruction":"Describe the room after the pause"}),
        ),
    ] {
        task["req_id"] = json!(Uuid::new_v4());
        task["type"] = json!(kind);
        task["data"] = data;
        write
            .write_all(format!("{task}\n").as_bytes())
            .await
            .unwrap();
        let call = timeout(Duration::from_secs(10), calls.recv())
            .await
            .unwrap()
            .unwrap();
        let id = call
            .context
            .runtime_context
            .as_ref()
            .unwrap()
            .current_observation
            .unwrap();
        assert_ne!(id, event);
        let observation = call
            .context
            .view
            .messages()
            .into_iter()
            .find(|row| row.event_id == id)
            .unwrap();
        assert_eq!(
            observation.fields["provenance"]["trigger"],
            "automatic_reaction"
        );
        call.reply.send(Arc::from("I am looking around.")).unwrap();
        assert_eq!(
            receive_unity(&mut reader, "task_update", true).await["status"],
            "SUCCESS"
        );
    }

    let edited =
        SettingsApi::edit::<CaptureSettings>(|settings| settings.game_images_allowed = false)
            .unwrap();
    let settings = receive_settings_revision(&mut reader, edited.revision).await;
    assert_eq!(settings["body"]["MITA_CAMERA_CONTINUOUS"], false);
    task["req_id"] = json!(Uuid::new_v4());
    task["type"] = json!("answer");
    task["data"] = json!({"message":"Can you hear me?"});
    write
        .write_all(format!("{task}\n").as_bytes())
        .await
        .unwrap();
    let call = timeout(Duration::from_secs(10), calls.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        call.context
            .runtime_context
            .as_ref()
            .unwrap()
            .current_observation
            .is_none()
    );
    let retained = call.context.view.message_by_event(event).unwrap();
    assert!(retained.content.contains("Image withheld"));
    assert!(
        parse_message_content(&retained.fields["content"])
            .unwrap()
            .iter()
            .all(|part| part.asset().is_none())
    );
    let archived = app
        .character(CharacterId::Kind)
        .unwrap()
        .get_context(app.at())
        .await
        .unwrap();
    let original = archived.view.message_by_event(event).unwrap();
    assert_eq!(
        parse_message_content(&original.fields["content"])
            .unwrap()
            .iter()
            .filter(|part| part.asset().is_some())
            .count(),
        2
    );
    call.reply.send(Arc::from("Yes.")).unwrap();
    assert_eq!(
        receive_unity(&mut reader, "task_update", true).await["status"],
        "SUCCESS"
    );

    task["type"] = json!("camera_snapshot_result");
    task["data"] = json!({"message":"Camera snapshot taken"});
    task["context"]["image_base64_list"] = json!([STANDARD.encode(new)]);
    let head = app.at().through;
    for (disabled, sources) in [
        (true, vec![json!("mita_camera")]),
        (
            false,
            vec![json!("tv_observer"), json!("easel"), json!(null)],
        ),
    ] {
        if !disabled {
            let edited = SettingsApi::edit::<CaptureSettings>(|settings| {
                settings.game_images_allowed = true;
                settings.game_camera.continuous = false;
                settings.game_camera.on_demand = true;
            })
            .unwrap();
            let wire = receive_settings_revision(&mut reader, edited.revision).await;
            assert_eq!(wire["body"]["MITA_CAMERA_ON_DEMAND"], true);
        }
        for source in sources {
            task["req_id"] = json!(Uuid::new_v4());
            task["context"]["image_source"] = source;
            write
                .write_all(format!("{task}\n").as_bytes())
                .await
                .unwrap();
            let reply = receive_unity(&mut reader, "task_update", true).await;
            assert_eq!(reply["status"], "ABORTED", "{reply}");
            let reason = if disabled {
                "snapshots are disabled"
            } else {
                "Mita camera source"
            };
            assert!(
                reply["body"]["error"].as_str().unwrap().contains(reason),
                "{reply}"
            );
            assert_eq!(app.at().through, head);
            assert!(calls.try_recv().is_err());
        }
    }
    task["req_id"] = json!(Uuid::new_v4());
    task["context"]["image_source"] = json!("mita_camera");
    write
        .write_all(format!("{task}\n").as_bytes())
        .await
        .unwrap();
    let call = timeout(Duration::from_secs(10), calls.recv())
        .await
        .unwrap()
        .unwrap();
    let id = call
        .context
        .runtime_context
        .as_ref()
        .unwrap()
        .current_observation
        .unwrap();
    let observation = call
        .context
        .view
        .messages()
        .into_iter()
        .find(|row| row.event_id == id)
        .unwrap();
    assert_eq!(observation.fields["provenance"]["mode"], "on_demand");
    let other = app
        .character(CharacterId::Crazy)
        .unwrap()
        .get_context(app.at())
        .await
        .unwrap();
    assert!(
        other
            .view
            .messages()
            .iter()
            .all(|message| message.event_id != id)
    );
    call.reply.send(Arc::from("I see the room again.")).unwrap();
    assert_eq!(
        receive_unity(&mut reader, "task_update", true).await["status"],
        "SUCCESS"
    );

    app.shutdown().await.unwrap();
    std::fs::remove_dir_all(root).ok();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unity_settings_persistence_does_not_repeat_the_same_revision() {
    use neuromita::settings::{DialogueSettings, SettingsApi};
    use tokio::{
        io::{AsyncWriteExt, BufReader},
        net::TcpStream,
    };

    let _lock = TEST_LOCK.lock().await;
    let (sent, _calls) = mpsc::unbounded_channel();
    let mut config = config(sent);
    config.game_link = Some(neuromita::game_link::GameLinkConfig::new(
        "127.0.0.1:0".parse().unwrap(),
    ));
    let app = ApplicationLifecycle::start(config).await.unwrap();
    SettingsApi::flush().await.unwrap();
    let (read, mut write) = TcpStream::connect(app.game_link().unwrap().address())
        .await
        .unwrap()
        .into_split();
    let mut reader = BufReader::new(read);
    write
        .write_all(b"{\"action\":\"hello\",\"client_role\":\"game\"}\n")
        .await
        .unwrap();
    receive_unity(&mut reader, "hello_ack", false).await;
    let initial = receive_unity(&mut reader, "loaded_settings", false).await;
    SettingsApi::retry_save().unwrap();
    SettingsApi::flush().await.unwrap();
    assert!(
        timeout(
            Duration::from_millis(250),
            receive_unity(&mut reader, "loaded_settings", false)
        )
        .await
        .is_err(),
        "persistence-only changes must not replay Unity settings"
    );

    let edited = SettingsApi::edit::<DialogueSettings>(|s| s.game_master_enabled = true).unwrap();
    let next = receive_unity(&mut reader, "loaded_settings", false).await;
    assert_ne!(
        initial["body"]["settings_revision"],
        next["body"]["settings_revision"]
    );
    assert_eq!(next["body"]["settings_revision"], edited.revision);
    assert_eq!(next["body"]["GM_ON"], true);
    SettingsApi::flush().await.unwrap();
    assert!(
        timeout(
            Duration::from_millis(250),
            receive_unity(&mut reader, "loaded_settings", false)
        )
        .await
        .is_err()
    );
    write
        .write_all(b"{\"action\":\"get_settings\"}\n")
        .await
        .unwrap();
    assert_eq!(
        receive_unity(&mut reader, "loaded_settings", false).await,
        next
    );
    app.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unity_dialogue_settings_reach_the_game_and_preserve_direct_replies() {
    use neuromita::settings::{DialogueSettings, SettingsApi};
    use tokio::{
        io::{AsyncWriteExt, BufReader},
        net::TcpStream,
    };

    let _lock = TEST_LOCK.lock().await;
    let (sent, mut calls) = mpsc::unbounded_channel();
    let mut config = config(sent);
    config.game_link = Some(neuromita::game_link::GameLinkConfig::new(
        "127.0.0.1:0".parse().unwrap(),
    ));
    let app = ApplicationLifecycle::start(config).await.unwrap();
    let (read, mut write) = TcpStream::connect(app.game_link().unwrap().address())
        .await
        .unwrap()
        .into_split();
    let mut reader = BufReader::new(read);
    write
        .write_all(b"{\"action\":\"hello\",\"client_role\":\"game\"}\n")
        .await
        .unwrap();
    receive_unity(&mut reader, "hello_ack", false).await;
    let initial = receive_unity(&mut reader, "loaded_settings", false).await;
    assert_eq!(initial["body"]["GM_ON"], false);
    assert_eq!(initial["body"]["GM_REPEAT"], 2);
    assert_eq!(initial["body"]["MITA_DIALOGUE_AUTO"], true);
    assert_eq!(initial["body"]["DIALOGUE_AUTO_ROUNDS"], 1);
    assert_eq!(initial["body"]["DIALOGUE_MAX_CHAIN_TURNS"], 24);
    assert_eq!(initial["body"]["DIALOGUE_MAX_CONTINUES"], 3);

    let edited = SettingsApi::edit::<DialogueSettings>(|settings| {
        settings.game_master_enabled = true;
        settings.game_master_repeat = 100;
        settings.automatic = false;
        settings.minimum_rounds = 2;
        settings.maximum_chain_turns = 5;
        settings.maximum_continuations = 0;
    })
    .unwrap();
    let changed = receive_settings_revision(&mut reader, edited.revision).await;
    assert_eq!(changed["body"]["GM_ON"], true);
    assert_eq!(changed["body"]["GM_REPEAT"], 100);
    for invalid in [0, 101] {
        assert!(
            SettingsApi::edit::<DialogueSettings>(|settings| settings.game_master_repeat = invalid)
                .is_err()
        );
    }
    assert_eq!(changed["body"]["MITA_DIALOGUE_AUTO"], false);
    assert_eq!(changed["body"]["DIALOGUE_AUTO_ROUNDS"], 2);
    assert_eq!(changed["body"]["DIALOGUE_MAX_CHAIN_TURNS"], 5);
    assert_eq!(changed["body"]["DIALOGUE_MAX_CONTINUES"], 0);
    assert!(
        SettingsApi::edit::<DialogueSettings>(|settings| settings.maximum_continuations = 13)
            .is_err()
    );

    let task = json!({
        "action":"create_task","req_id":Uuid::new_v4(),"type":"answer","character":"Kind","sender":"Player",
        "participants":["Kind"],"data":{"message":"Can you hear me?", "unity_retry_message_id":"forged"},"context":{}
    });
    write
        .write_all(format!("{task}\n").as_bytes())
        .await
        .unwrap();
    let key = format!("in:{}", task["req_id"].as_str().unwrap());
    let pending = receive_unity(&mut reader, "task_update", false).await;
    assert_eq!(pending["status"], "PENDING");
    assert_eq!(pending["body"]["data"]["unity_retry_message_id"], key);
    let call = timeout(Duration::from_secs(10), calls.recv())
        .await
        .unwrap()
        .unwrap();
    call.reply.send(Arc::from("Yes.")).unwrap();
    let reply = receive_unity(&mut reader, "task_update", true).await;
    assert_eq!(reply["status"], "SUCCESS");
    assert_eq!(reply["body"]["data"]["unity_retry_message_id"], key);
    write
        .write_all(format!("{task}\n").as_bytes())
        .await
        .unwrap();
    let repeat = receive_unity(&mut reader, "task_update", true).await;
    assert_eq!(repeat["uid"], reply["uid"]);
    assert_eq!(repeat["body"]["data"]["unity_retry_message_id"], key);
    assert!(calls.try_recv().is_err());
    app.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unity_novel_negotiates_protocol_and_preserves_visual_dialogue() {
    use neuromita::settings::{
        HistoryGenerationMode, HistoryGenerationSettings, SettingsApi, VoiceSettings,
    };
    use tokio::{
        io::{AsyncWriteExt, BufReader},
        net::TcpStream,
    };

    struct NovelProvider(mpsc::UnboundedSender<neuromita::generation::GenerationInput>);
    impl GenerationProvider for NovelProvider {
        fn kind(&self) -> ProviderKind {
            ProviderKind::Gemini
        }
        fn generate(
            &self,
            context: neuromita::generation::GenerationInput,
            _template: ProviderTemplate,
        ) -> ProviderFuture<'_> {
            Box::pin(async move {
                self.0
                    .send(context)
                    .map_err(|_| GenerationError::Transport("test receiver stopped".into()))?;
                neuromita::generation::StructuredResponse::parse(&json!({"segments":[{
                    "text":"Look at my ring!", "emotions":["happy"], "animations":["patting"],
                    "intents":[{"type":"novel.pose","payload":{"pose":"ring"}},{"type":"novel.move","payload":{"room":"kitchen"}},{"type":"inventory.collect","payload":{"item":"ring"}}]
                }],"attitude_change":4,"memory_add":["high|Not a novel effect"]}).to_string())
            })
        }
    }

    let _lock = TEST_LOCK.lock().await;
    let (unused, _) = mpsc::unbounded_channel();
    let (sent, mut calls) = mpsc::unbounded_channel();
    let mut config = config(unused);
    config.generator =
        ResponseGenerator::new([Arc::new(NovelProvider(sent)) as Arc<dyn GenerationProvider>])
            .unwrap();
    config.game_link = Some(neuromita::game_link::GameLinkConfig::new(
        "127.0.0.1:0".parse().unwrap(),
    ));
    config.prompts = Some(Arc::new(neuromita::prompts::PromptCatalog::new(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Prompts"),
    )));
    let app = ApplicationLifecycle::start(config).await.unwrap();
    SettingsApi::edit::<HistoryGenerationSettings>(|settings| {
        settings.mode = HistoryGenerationMode::Keyword
    })
    .unwrap();
    enable_fixture_tts();
    SettingsApi::edit::<VoiceSettings>(|settings| settings.in_game = true).unwrap();

    let mut old = None;
    for index in 0..44 {
        let msg = ConversationMessage::new(
            format!("novel-history-{index}"),
            ConversationSpeaker::Player,
            json!(format!("Line {index}")),
            [CharacterId::TwoD],
        );
        if old.is_none() {
            old = Some(msg.id);
        }
        app.publish_conversation_message(app.timeline_selection(), msg)
            .unwrap();
    }
    let (read, mut write) = TcpStream::connect(app.game_link().unwrap().address())
        .await
        .unwrap()
        .into_split();
    let mut reader = BufReader::new(read);
    write
        .write_all(b"{\"action\":\"hello\",\"client_role\":\"game\"}\n")
        .await
        .unwrap();
    assert_eq!(
        receive_unity(&mut reader, "hello_ack", false).await["novel_protocol_version"],
        1
    );
    receive_unity(&mut reader, "loaded_settings", false).await;
    let mut task = json!({"action":"create_task","req_id":Uuid::new_v4(),"type":"answer","character":"TwoD","sender":"Player",
        "participants":["Player","TwoD"],"data":{"message":"Show me your ring"},"context":{"novel":{"version":2,"session":"test","player_room":"hall","mita_room":"hall","pose":"neutral"}}});
    write
        .write_all(format!("{task}\n").as_bytes())
        .await
        .unwrap();
    assert_eq!(
        receive_unity(&mut reader, "task_update", true).await["status"],
        "ABORTED"
    );
    assert!(calls.try_recv().is_err());

    task["req_id"] = json!(Uuid::new_v4());
    task["context"]["novel"]["version"] = json!(1);
    write
        .write_all(format!("{task}\n").as_bytes())
        .await
        .unwrap();
    let call = timeout(Duration::from_secs(10), calls.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(call.character_id, CharacterId::TwoD);
    let runtime = call.runtime_context.as_ref().unwrap();
    assert_eq!(
        runtime.executor,
        neuromita::game_context::GameExecutor::Novel
    );
    assert!(runtime.render().contains("hall"));
    assert!(!runtime.render().contains("session"));
    assert!(call.prepared_knowledge.is_none());
    assert!(!call.tool_settings.enabled);
    assert_eq!(call.tool_settings.max_depth, 0);
    assert!(
        call.history_window
            .as_ref()
            .unwrap()
            .is_archived(old.unwrap())
    );
    assert_eq!(call.history_window.as_ref().unwrap().archived_count(), 5);
    let prompt = call.prompt.as_ref().unwrap();
    assert!(
        prompt
            .stable
            .iter()
            .chain(prompt.dynamic.iter())
            .any(|segment| segment.contains("novel.transform"))
    );
    let frame = receive_unity(&mut reader, "task_update", true).await;
    assert_eq!(frame["status"], "SUCCESS", "{frame}");
    let result = &frame["body"]["result"];
    assert!(result.get("voiceover_path").is_none());
    let segment = &result["segments"][0];
    assert_eq!(segment["intents"].as_array().unwrap().len(), 2);
    assert_eq!(segment["intents"][0]["type"], "novel.pose");
    assert_eq!(segment["intents"][1]["type"], "novel.move");
    assert!(segment.get("animations").is_none());
    let view = app
        .character(CharacterId::TwoD)
        .unwrap()
        .get_context(app.at())
        .await
        .unwrap();
    assert_eq!(view.view.messages().len(), 46);
    assert_eq!(
        app.character(CharacterId::Kind)
            .unwrap()
            .get_context(app.at())
            .await
            .unwrap()
            .view
            .messages()
            .len(),
        0
    );
    app.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn legacy_unity_gets_tool_openers_once_in_terminal_dialogue() {
    check_tool_openers(false, OpenerVoice::Off).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opted_in_unity_gets_ordered_openers_before_final_and_no_replay() {
    check_tool_openers(true, OpenerVoice::Off).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tool_opener_voice_failure_keeps_final_audio_and_no_replay() {
    check_tool_openers(true, OpenerVoice::FailSecond).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stalled_tool_opener_voice_yields_to_final_answer() {
    check_tool_openers(true, OpenerVoice::StallSecond).await;
}

#[derive(Clone, Copy, PartialEq)]
enum OpenerVoice {
    Off,
    FailSecond,
    StallSecond,
    Silero,
    ImportedSilero,
    Unity,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[cfg(feature = "sqlite-system")]
#[ignore = "pair with RustSileroRetriedPlayerTurn in isolated Unity Play Mode"]
async fn unity_silero_retry_play_mode() {
    let _lock = TEST_LOCK.lock().await;
    let root = std::path::PathBuf::from(std::env::var_os("NEUROMITA_TEST_SILERO_ROOT").unwrap());
    assert!(
        root.join("AIData/WorkerPackages/silero-tts/package.json")
            .is_file()
    );
    let (sent, mut calls) = mpsc::unbounded_channel();
    let mut cfg = config(sent).with_ai_hub_install_root(root.clone());
    cfg.timeline = TimelineConfig::Persistent {
        database: root.join(format!("unity-retry-{}.sqlite3", Uuid::new_v4())),
    };
    cfg.game_link = Some(neuromita::game_link::GameLinkConfig::new(
        "127.0.0.1:0".parse().unwrap(),
    ));
    let app = ApplicationLifecycle::start(cfg).await.unwrap();
    neuromita::settings::SettingsApi::edit::<neuromita::settings::VoiceSettings>(|s| {
        s.in_game = true;
        s.in_launcher = false;
    })
    .unwrap();
    prepare_silero(&app).await;
    paired_player_retry(
        app,
        &mut calls,
        "UNITY_SILERO_RETRY_PORT",
        false,
        None,
        |_| {
            let mut answer = neuromita::generation::StructuredResponse::spoken("Сейчас проверю.");
            let mut last = neuromita::turn::ResponseSegment::spoken("Пять.");
            last.hint = Some("Проверь результат".into());
            answer.segments.push(last);
            answer
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[cfg(feature = "sqlite-system")]
#[ignore = "pair with RustRetriedGift in isolated Unity Play Mode"]
async fn unity_gift_retry_play_mode() {
    check_gift_retry(false, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[cfg(feature = "sqlite-system")]
#[ignore = "pair with RustReconnectedGift in isolated Unity Play Mode"]
async fn unity_gift_reconnect_play_mode() {
    check_gift_retry(true, false).await;
}

#[cfg(feature = "sqlite-system")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "pair with RustRestartedGift in isolated Unity Play Mode"]
async fn unity_gift_restart_play_mode() {
    check_gift_retry(true, true).await;
}

#[cfg(feature = "sqlite-system")]
async fn check_gift_retry(reconnect: bool, restart: bool) {
    let _lock = TEST_LOCK.lock().await;
    let (sent, mut calls) = mpsc::unbounded_channel();
    let mut cfg = config(sent);
    let root = hardcore::Database::new();
    cfg.timeline = TimelineConfig::Persistent {
        database: root.path(),
    };
    cfg.game_link = Some(neuromita::game_link::GameLinkConfig::new(
        "127.0.0.1:0".parse().unwrap(),
    ));
    let app = ApplicationLifecycle::start(cfg).await.unwrap();
    let attempt = paired_player_retry(
        app,
        &mut calls,
        "UNITY_GIFT_RETRY_PORT",
        reconnect,
        restart.then(|| root.path()),
        |token| {
            let mut answer = neuromita::generation::StructuredResponse::spoken("Спасибо!");
            answer.segments[0].intents.push(
                serde_json::from_value(json!({
                    "type":"inventory.respond_to_mita_offer",
                    "payload":{"offer_id":token.expect("Unity gift token"),"accept":true}
                }))
                .unwrap(),
            );
            answer
        },
    )
    .await;
    let database = rusqlite::Connection::open(root.path()).unwrap();
    let receipts: Vec<String> = database.prepare(
        "SELECT json_extract(fact_json, '$.draft.payload.unity_action_receipt')
         FROM timeline_events WHERE json_type(fact_json, '$.draft.payload.unity_action_receipt') IS NOT NULL",
    ).unwrap().query_map([], |row| row.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
    assert_eq!(receipts.len(), 1, "{receipts:?}");
    let receipt: serde_json::Value = serde_json::from_str(&receipts[0]).unwrap();
    assert_eq!(receipt["turn_uid"], json!(attempt));
    assert_eq!(receipt["field"], "intents");
    assert_eq!(receipt["status"], "applied");
}

#[cfg(feature = "sqlite-system")]
async fn paired_player_retry(
    app: ApplicationLifecycle,
    calls: &mut mpsc::UnboundedReceiver<LlmCall>,
    port_label: &str,
    reconnect: bool,
    restart: Option<std::path::PathBuf>,
    respond: impl FnOnce(Option<&str>) -> neuromita::generation::StructuredResponse,
) -> Uuid {
    fn offer(call: &LlmCall) -> Option<&str> {
        call.context
            .runtime_context
            .as_ref()?
            .world
            .get("player_gift_offer_id")?
            .as_str()
    }
    let link = app.game_link().unwrap();
    let mut retry = link.observe_unity_retry();
    eprintln!("{port_label}={}", link.address().port());
    let first = timeout(Duration::from_secs(180), calls.recv())
        .await
        .unwrap()
        .unwrap();
    let token = offer(&first).map(str::to_owned);
    drop(first);
    let app = if let Some(database) = restart {
        let address = link.address();
        let mut connections = link.observe_connections();
        timeout(Duration::from_secs(20), async {
            while link.connected_sessions() != 0 {
                tokio::select! {
                    change = connections.changed() => change.unwrap(),
                    call = calls.recv() => drop(call.unwrap()),
                }
            }
        })
        .await
        .unwrap();
        app.shutdown().await.unwrap();
        let (sent, incoming) = mpsc::unbounded_channel();
        *calls = incoming;
        let mut cfg = config(sent);
        cfg.timeline = TimelineConfig::Persistent { database };
        cfg.game_link = Some(neuromita::game_link::GameLinkConfig::new(address));
        let next = ApplicationLifecycle::start(cfg).await.unwrap();
        retry = next.game_link().unwrap().observe_unity_retry();
        assert!(retry.borrow().is_none());
        let root =
            std::path::PathBuf::from(std::env::var_os("NEUROMITA_EDITOR_SAVE_ROOT").unwrap());
        let gift = token.as_deref().unwrap();
        assert!(gift.len() == 32 && gift.bytes().all(|b| b.is_ascii_hexdigit()));
        std::fs::File::create_new(root.join(format!("gift-restart-{gift}"))).unwrap();
        next
    } else {
        app
    };
    let link = app.game_link().unwrap();
    let (session, failed) = timeout(Duration::from_secs(15), async {
        loop {
            tokio::select! {
                change = retry.changed() => {
                    change.unwrap();
                    if let Some(binding) = *retry.borrow_and_update()
                        && (binding.origin != binding.recipient) == reconnect
                    {
                        break (binding.recipient, binding.failed);
                    }
                }
                call = calls.recv() => drop(call.unwrap()),
            }
        }
    })
    .await
    .unwrap();
    let attempt = link.retry_unity_reply(session, failed).unwrap();
    assert_ne!(attempt, failed);
    assert!(link.retry_unity_reply(session, failed).is_err());
    let call = timeout(Duration::from_secs(10), calls.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(offer(&call), token.as_deref());
    call.reply.structured(respond(token.as_deref()));
    let mut connections = link.observe_connections();
    timeout(Duration::from_secs(35), async {
        while link.connected_sessions() != 0 {
            connections.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    let context = app
        .character(CharacterId::Kind)
        .unwrap()
        .get_context(app.at())
        .await
        .unwrap();
    let messages = context.view.messages();
    let expected_receipts = usize::from(token.is_some());
    assert_eq!(messages.len(), 2 + expected_receipts);
    assert_eq!(
        messages
            .iter()
            .filter(|m| m.kind == EventKind::PlayerMessage)
            .count(),
        1
    );
    assert_eq!(
        messages
            .iter()
            .filter(|m| m.kind == EventKind::CharacterObservation)
            .count(),
        expected_receipts
    );
    assert!(calls.try_recv().is_err());
    assert!(retry.borrow().is_none());
    app.shutdown().await.unwrap();
    attempt
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[cfg(feature = "sqlite-system")]
#[ignore = "pair with Unity Play Mode on an isolated local Silero installation"]
async fn unity_silero_play_mode() {
    check_tool_openers(false, OpenerVoice::Unity).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires an isolated local Silero v5_ru installation in NEUROMITA_TEST_SILERO_ROOT"]
async fn live_silero_tool_openers() {
    check_tool_openers(true, OpenerVoice::Silero).await;
    check_tool_openers(false, OpenerVoice::Silero).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires an isolated local Silero v5_ru installation in NEUROMITA_TEST_SILERO_ROOT"]
async fn live_python_silero_profile_tool_openers() {
    check_tool_openers(true, OpenerVoice::ImportedSilero).await;
}

async fn import_silero_voice(app: &ApplicationLifecycle) -> neuromita::settings::PythonUndo {
    use neuromita::settings::PythonFolderReview;
    let settings = &app.presenter().settings;
    let root = std::env::temp_dir().join(format!("python-live-{}", Uuid::new_v4()));
    let folder = root.join("Settings");
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("voice_model_settings.json");
    std::fs::write(&file, br#"{"silero_rvc_onnx":{"silero_rvc_pitch":6}}"#).unwrap();
    let initial = settings.snapshot().unwrap();
    let mut review = PythonFolderReview::inspect_voice(root.clone(), &initial).unwrap();
    let index = review
        .imported()
        .iter()
        .position(|key| key == "silero_rvc_onnx.v5_ru.Kind")
        .unwrap();
    review.select(index, true);
    let undo = settings.apply_python_folder(review).await.unwrap();
    std::fs::remove_file(file).unwrap();
    std::fs::remove_dir(folder).unwrap();
    std::fs::remove_dir(root).unwrap();
    let current = settings.snapshot().unwrap();
    let voice = current
        .values
        .worker_inference
        .options("silero-tts", "v5_ru")
        .voice("v5_ru", CharacterId::Kind);
    assert_eq!((voice.speaker.as_str(), voice.pitch), ("kseniya", 1));
    assert_eq!(current.values.speech, initial.values.speech);
    eprintln!(
        "Reviewed Silero profile: Kind v5_ru {} pitch {:+}, RVC unchanged",
        voice.speaker, voice.pitch
    );
    undo
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SileroStart {
    Manual,
    OnDemand,
    Preload,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires an isolated local Silero v5_ru installation in NEUROMITA_TEST_SILERO_ROOT"]
async fn silero_first_turn_modes_share_one_worker_and_reuse_it_for_warm_speech() {
    use neuromita::ai_runtime::{AiService, runtime_status::RuntimePhase};
    use neuromita::settings::{SettingsApi, VoiceSettings};

    fn submit(id: CharacterId) -> neuromita::request::RequestHandle {
        let input =
            ChatApi::publish_message(id, UserInput::new("Скажи привет".into()).unwrap()).unwrap();
        ChatApi::reply(ReplyRequest::new(id, input, RequestSource::Presenter)).unwrap()
    }

    async fn verify(handle: neuromita::request::RequestHandle, expect_audio: bool) {
        let state = timeout(Duration::from_secs(120), handle.wait())
            .await
            .unwrap()
            .unwrap();
        match &state.state {
            RequestState::Finished(RequestOutcome::Success(reply)) if expect_audio => {
                let wav = &reply
                    .audio
                    .as_ref()
                    .expect("expected an audio artifact")
                    .bytes;
                assert!(wav.len() > 44 && wav.starts_with(b"RIFF"));
                eprintln!(
                    "{} bytes, {} Hz",
                    wav.len(),
                    u32::from_le_bytes(wav[24..28].try_into().unwrap())
                );
            }
            RequestState::Finished(RequestOutcome::VoiceGenerationFailed {
                response,
                error: neuromita::voice::VoiceError::Unavailable,
            }) if !expect_audio => {
                assert_eq!(response.text.as_ref(), "Привет.");
                assert!(response.audio.is_none());
            }
            RequestState::Finished(RequestOutcome::VoiceGenerationFailed { error, .. }) => {
                panic!("synthesis failed: {error:?}")
            }
            _ => panic!("unexpected reply outcome"),
        }
    }

    let _lock = TEST_LOCK.lock().await;
    let root = std::path::PathBuf::from(std::env::var_os("NEUROMITA_TEST_SILERO_ROOT").unwrap());
    assert!(
        root.join("AIData/WorkerPackages/silero-tts/package.json")
            .is_file()
    );
    assert!(!root.join("UserData").exists());
    for mode in [
        SileroStart::Manual,
        SileroStart::OnDemand,
        SileroStart::Preload,
    ] {
        let (sent, mut calls) = mpsc::unbounded_channel();
        let app = ApplicationLifecycle::start(config(sent).with_ai_hub_install_root(root.clone()))
            .await
            .unwrap();
        SettingsApi::edit::<VoiceSettings>(|s| s.in_launcher = true).unwrap();
        configure_silero(mode);
        if mode == SileroStart::Preload {
            wait_silero(&app).await;
        } else {
            assert_eq!(
                app.presenter()
                    .ai_runtime
                    .refresh_status()
                    .await
                    .service(AiService::Tts)
                    .phase,
                RuntimePhase::Stopped
            );
        }
        if mode == SileroStart::Manual {
            let cold = submit(CharacterId::Crazy);
            timeout(Duration::from_secs(5), calls.recv())
                .await
                .unwrap()
                .unwrap()
                .reply
                .send("Привет.".into())
                .unwrap();
            verify(cold, false).await;
            assert_eq!(
                app.presenter()
                    .ai_runtime
                    .refresh_status()
                    .await
                    .service(AiService::Tts)
                    .phase,
                RuntimePhase::Stopped
            );
            let presenter = app.presenter();
            presenter
                .ai_runtime
                .start_local_tts(&presenter.settings)
                .unwrap();
            wait_silero(&app).await;
        }
        let began = std::time::Instant::now();
        let a = submit(CharacterId::Crazy);
        let b = submit(CharacterId::Kind);
        for _ in 0..2 {
            timeout(Duration::from_secs(5), calls.recv())
                .await
                .unwrap()
                .unwrap()
                .reply
                .send("Привет.".into())
                .unwrap();
        }
        tokio::join!(verify(a, true), verify(b, true));
        let generation = app
            .presenter()
            .ai_runtime
            .refresh_status()
            .await
            .service(AiService::Tts)
            .generation
            .unwrap();
        eprintln!(
            "{mode:?} concurrent replies {:?}, worker {generation}",
            began.elapsed()
        );
        let began = std::time::Instant::now();
        let warm = submit(CharacterId::Kind);
        timeout(Duration::from_secs(5), calls.recv())
            .await
            .unwrap()
            .unwrap()
            .reply
            .send("Привет.".into())
            .unwrap();
        verify(warm, true).await;
        assert_eq!(
            app.presenter()
                .ai_runtime
                .refresh_status()
                .await
                .service(AiService::Tts)
                .generation,
            Some(generation)
        );
        eprintln!("{mode:?} warm reply {:?}", began.elapsed());
        app.shutdown().await.unwrap();
    }
}

async fn prepare_silero(app: &ApplicationLifecycle) {
    configure_silero(SileroStart::Preload);
    wait_silero(app).await;
}

fn configure_silero(mode: SileroStart) {
    use neuromita::ai_runtime::AiService;
    use neuromita::settings::{SettingsApi, SpeechModelReference, SpeechSettings, TtsBackend};
    SettingsApi::edit::<neuromita::settings::NativeWorkerSettings>(|settings| {
        *settings = serde_json::from_value(json!({
            "silero-tts":{"v5_ru":{"backend":"flex","gpu":null}}
        }))
        .unwrap();
    })
    .unwrap();
    SettingsApi::edit::<SpeechSettings>(|s| {
        s.select_model(
            AiService::Tts,
            Some(SpeechModelReference::rust("v5_ru", "silero-tts")),
        )
        .unwrap();
        s.tts.enabled = true;
        s.tts.backend = TtsBackend::Local;
        s.tts.local_auto_load = mode == SileroStart::Preload;
        s.tts.local_lazy_init = mode == SileroStart::OnDemand;
    })
    .unwrap();
}

async fn wait_silero(app: &ApplicationLifecycle) {
    use neuromita::ai_runtime::{AiService, runtime_status::RuntimePhase};
    let start = std::time::Instant::now();
    loop {
        let status = app
            .presenter()
            .ai_runtime
            .refresh_status()
            .await
            .service(AiService::Tts);
        if status.phase == RuntimePhase::ModelReady {
            eprintln!(
                "Silero ready after {:?}: {:?}",
                start.elapsed(),
                status.active_model
            );
            break;
        }
        assert!(
            status.phase != RuntimePhase::Failed && start.elapsed() < Duration::from_secs(90),
            "local model failed to start: {status:?}"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

async fn check_tool_openers(interim: bool, mode: OpenerVoice) {
    use neuromita::voice::{
        AudioArtifact, AudioFormat, VoiceError, VoiceFuture, VoiceOptions, VoiceProvider,
    };
    struct Speech {
        mode: OpenerVoice,
        calls: mpsc::UnboundedSender<(Arc<str>, VoiceOptions)>,
    }
    fn wave(value: i16) -> Vec<u8> {
        neuromita::audio::segment::SpeechSegment {
            samples: vec![value; 160],
        }
        .as_wav()
        .unwrap()
    }
    impl VoiceProvider for Speech {
        fn synthesize(&self, text: Arc<str>, options: VoiceOptions) -> VoiceFuture<'_> {
            Box::pin(async move {
                self.calls.send((text.clone(), options)).unwrap();
                let value = match text.as_ref() {
                    "Сейчас проверю." => 1,
                    "Перепроверю." if self.mode == OpenerVoice::StallSecond => {
                        std::future::pending().await
                    }
                    "Перепроверю." => return Err(VoiceError::Unavailable),
                    "Пять." => 3,
                    _ => panic!("unexpected speech: {text}"),
                };
                Ok(AudioArtifact {
                    format: AudioFormat::Wave,
                    bytes: wave(value).into(),
                })
            })
        }
    }
    let (tx, mut calls) = mpsc::unbounded_channel();
    let live = matches!(
        mode,
        OpenerVoice::Silero | OpenerVoice::ImportedSilero | OpenerVoice::Unity
    );
    let voiced = mode != OpenerVoice::Off;
    let mut artifacts = Vec::new();
    use neuromita::generation::{StructuredResponse, ToolCall, ToolSettings};
    use neuromita::settings::SettingsApi;
    use tokio::{
        io::{AsyncWriteExt, BufReader},
        net::TcpStream,
    };
    struct Calculator {
        interim: bool,
        finish: Arc<tokio::sync::Semaphore>,
    }
    impl GenerationProvider for Calculator {
        fn kind(&self) -> ProviderKind {
            ProviderKind::Gemini
        }
        fn generate(
            &self,
            input: neuromita::generation::GenerationInput,
            _: ProviderTemplate,
        ) -> ProviderFuture<'_> {
            let interim = self.interim;
            let finish = self.finish.clone();
            Box::pin(async move {
                // Every structured tool exchange contributes a call and a result.
                if input.tool_history.is_empty() || (interim && input.tool_history.len() == 2) {
                    let mut response =
                        StructuredResponse::spoken(if input.tool_history.is_empty() {
                            "Сейчас проверю."
                        } else {
                            "Перепроверю."
                        });
                    response.tool_call = Some(ToolCall {
                        name: "calculator".into(),
                        args: json!({"expression":"2+3"}).as_object().unwrap().clone(),
                        native_origin: None,
                    });
                    return Ok(response);
                }
                assert_eq!(input.tool_history.len(), if interim { 4 } else { 2 });
                assert!(input.tool_history.last().unwrap().text.contains('5'));
                if interim {
                    finish.acquire().await.unwrap().forget();
                }
                Ok(StructuredResponse::spoken("Пять."))
            })
        }
    }
    let _lock = TEST_LOCK.lock().await;
    let finish = Arc::new(tokio::sync::Semaphore::new(0));
    let mut config = config_with_provider(Arc::new(Calculator {
        interim,
        finish: finish.clone(),
    }));
    if live {
        let root =
            std::path::PathBuf::from(std::env::var_os("NEUROMITA_TEST_SILERO_ROOT").unwrap());
        assert!(
            root.join("AIData/WorkerPackages/silero-tts/package.json")
                .is_file()
        );
        #[cfg(feature = "sqlite-system")]
        if mode == OpenerVoice::Unity {
            config.timeline = TimelineConfig::Persistent {
                database: root.join(format!("unity-{}.sqlite3", Uuid::new_v4())),
            };
        }
        config = config.with_ai_hub_install_root(root);
    } else {
        config.voice = Arc::new(Speech { mode, calls: tx });
    }
    config.game_link = Some(neuromita::game_link::GameLinkConfig::new(
        "127.0.0.1:0".parse().unwrap(),
    ));
    let app = ApplicationLifecycle::start(config).await.unwrap();
    SettingsApi::edit::<neuromita::settings::VoiceSettings>(|settings| settings.in_game = voiced)
        .unwrap();
    if live {
        prepare_silero(&app).await;
    } else if voiced {
        enable_fixture_tts();
    }
    SettingsApi::edit::<ToolSettings>(|tools| {
        tools.enabled = true;
        tools.calculator = true;
    })
    .unwrap();
    let voice_review = if mode == OpenerVoice::ImportedSilero {
        let before = app.presenter().settings.snapshot().unwrap();
        Some((before, import_silero_voice(&app).await))
    } else {
        None
    };
    if mode == OpenerVoice::Unity {
        eprintln!(
            "UNITY_SILERO_PORT={}",
            app.game_link().unwrap().address().port()
        );
        let kind = app.character(CharacterId::Kind).unwrap();
        let accepted = timeout(Duration::from_secs(120), async {
            loop {
                let context = kind.get_context(app.at()).await.unwrap();
                if context.view.messages().len() >= 2 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        })
        .await;
        if accepted.is_ok() {
            tokio::time::sleep(Duration::from_secs(5)).await;
            let context = kind.get_context(app.at()).await.unwrap();
            let messages = context.view.messages();
            assert_eq!(messages.len(), 2);
            assert_eq!(messages[0].content.trim(), "Сколько два плюс три?");
            assert_eq!(messages[1].content.trim(), "Сейчас проверю. Пять.");
        }
        app.shutdown().await.unwrap();
        accepted.expect("Unity did not complete its turn");
        return;
    }
    let (read, mut write) = TcpStream::connect(app.game_link().unwrap().address())
        .await
        .unwrap()
        .into_split();
    let mut reader = BufReader::new(read);
    write
        .write_all(b"{\"action\":\"hello\",\"client_role\":\"game\"}\n")
        .await
        .unwrap();
    receive_unity(&mut reader, "hello_ack", false).await;
    let mut task = json!({
        "action":"create_task","req_id":Uuid::new_v4(),"type":"answer","character":"Kind","sender":"Player",
        "participants":["Kind"],"data":{"message":"Сколько два плюс три?"},"context":{}
    });
    if interim {
        task["interim_tool_speech"] = json!(true);
    }
    write
        .write_all(format!("{task}\n").as_bytes())
        .await
        .unwrap();
    let pending = receive_unity(&mut reader, "task_update", false).await;
    assert_eq!(pending["status"], "PENDING", "{pending}");
    let uid = pending["uid"].as_str().unwrap();
    async fn next_dialogue(
        reader: &mut BufReader<tokio::net::tcp::OwnedReadHalf>,
    ) -> serde_json::Value {
        use tokio::io::AsyncBufReadExt;
        timeout(Duration::from_secs(10), async {
            loop {
                let mut line = String::new();
                assert!(reader.read_line(&mut line).await.unwrap() > 0);
                let frame: serde_json::Value = serde_json::from_str(&line).unwrap();
                if frame["type"] != "loaded_settings" {
                    return frame;
                }
            }
        })
        .await
        .expect("missing dialogue frame")
    }
    if interim {
        for (depth, text) in ["Сейчас проверю.", "Перепроверю."].iter().enumerate()
        {
            let mut expected = json!({"type":"dialogue_interim", "uid":uid,
                "opener_id":format!("{uid}:{depth}"), "phase":"pending", "text":text});
            assert_eq!(next_dialogue(&mut reader).await, expected);
            if voiced && !live {
                let (spoken, options) = timeout(Duration::from_secs(3), calls.recv())
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(&*spoken, *text);
                assert_eq!(options.character, Some(CharacterId::Kind));
                if depth == 1 && mode == OpenerVoice::StallSecond {
                    finish.add_permits(1);
                }
            }
            expected["phase"] = json!("ready");
            expected["voiceover_path"] = json!("");
            let ready = next_dialogue(&mut reader).await;
            if live || (voiced && depth == 0) {
                let path = ready["voiceover_path"].as_str().unwrap();
                if !live {
                    assert_eq!(std::fs::read(path).unwrap(), wave(1));
                }
                artifacts.push(path.to_owned());
                expected["voiceover_path"] = json!(path);
            }
            assert_eq!(ready, expected);
        }
        if mode != OpenerVoice::StallSecond {
            finish.add_permits(1);
        }
    }
    let mut frame = next_dialogue(&mut reader).await;
    if frame["status"] == "VOICING" {
        assert!(voiced);
        assert_eq!(frame["uid"], uid);
        assert_eq!(frame["body"]["result"], json!({}));
        frame = next_dialogue(&mut reader).await;
    }
    assert_eq!(frame["status"], "SUCCESS", "{frame}");
    let result = &frame["body"]["result"];
    if live {
        artifacts.push(result["voiceover_path"].as_str().unwrap().to_owned());
    } else if voiced {
        let (spoken, options) = calls.try_recv().unwrap();
        assert_eq!(&*spoken, "Пять.");
        assert_eq!(options.character, Some(CharacterId::Kind));
        let path = result["voiceover_path"].as_str().unwrap();
        assert_eq!(std::fs::read(path).unwrap(), wave(3));
        artifacts.push(path.to_owned());
    }
    if interim {
        assert_eq!(result["response"], "Пять.");
        assert_eq!(result["segments"].as_array().unwrap().len(), 1);
        let (read, mut writer) = TcpStream::connect(app.game_link().unwrap().address())
            .await
            .unwrap()
            .into_split();
        let mut replay = BufReader::new(read);
        writer
            .write_all(b"{\"action\":\"hello\",\"client_role\":\"game\"}\n")
            .await
            .unwrap();
        receive_unity(&mut replay, "hello_ack", false).await;
        writer
            .write_all(format!("{task}\n").as_bytes())
            .await
            .unwrap();
        let retried = next_dialogue(&mut replay).await;
        assert_eq!(retried["status"], "SUCCESS", "{retried}");
        assert_eq!(&retried["body"]["result"], result);
    } else {
        assert_eq!(result["response"], "Сейчас проверю. Пять.");
        assert_eq!(result["segments"].as_array().unwrap().len(), 2);
        assert_eq!(result["segments"][0], json!({"text":"Сейчас проверю."}));
        assert_eq!(result["segments"][1]["text"], "Пять.");
    }
    let view = app
        .character(CharacterId::Kind)
        .unwrap()
        .get_context(app.at())
        .await
        .unwrap();
    assert_eq!(view.view.messages().len(), 2);
    if let Some((before, undo)) = voice_review {
        app.presenter()
            .settings
            .undo_python_folder(undo)
            .await
            .unwrap();
        assert_eq!(
            app.presenter().settings.snapshot().unwrap().values,
            before.values
        );
    }
    app.shutdown().await.unwrap();
    assert!(calls.try_recv().is_err(), "unexpected repeated synthesis");
    if live {
        assert_eq!(artifacts.len(), if interim { 3 } else { 1 });
        let mut previous = Vec::new();
        for path in &artifacts {
            let bytes = std::fs::read(path).unwrap();
            assert!(
                bytes.starts_with(b"RIFF")
                    && bytes.len() > 44
                    && bytes[44..].iter().any(|b| *b != 0)
            );
            assert!(!previous.contains(&bytes));
            previous.push(bytes);
            if interim {
                eprintln!("Silero WAV: {path}");
            } else {
                eprintln!("Silero legacy WAV: {path}");
            }
        }
    } else {
        for path in artifacts {
            std::fs::remove_file(path).unwrap();
        }
    }
}
