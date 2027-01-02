use std::{num::NonZeroUsize, sync::Arc, time::Duration};

use neuromita::{
    api::ChatApi,
    app::{ApplicationConfig, ApplicationLifecycle, RuntimeLimits},
    character::CharacterId,
    generation::{
        GenerationPreset, GenerationProvider, ProviderTemplate, ResponseGenerator,
        gemini::{GeminiProvider, GeminiTemplate, GenerationSettings},
    },
    presentation::ChatPresenter,
    request::{
        CancelReason, CancelResult, ReactRequest, ReplyRequest, RequestHandle, RequestId,
        RequestOutcome, RequestSource, RequestState, SubmitError, UserInput,
    },
    timeline::EventContent,
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{mpsc, oneshot},
    task::{JoinHandle, JoinSet},
    time::timeout,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::core_runtime::TEST_LOCK as CORE_TEST_MUTEX;

#[tokio::test]
async fn explicit_prompt_set_requires_a_catalog_before_provider_invocation() {
    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
        preset(&server.endpoint),
        ResponseGenerator::new([
            Arc::new(GeminiProvider::new().unwrap()) as Arc<dyn GenerationProvider>
        ])
        .unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    ))
    .await
    .unwrap();
    use neuromita::settings::SettingsError;

    let settings = &app.presenter().settings.characters;
    let before = settings.profile(CharacterId::Crazy).unwrap();
    assert!(matches!(
        settings
            .for_character(CharacterId::Crazy)
            .prompt_set
            .set(Some("Default".into())),
        Err(SettingsError::Validation(_))
    ));
    assert_eq!(settings.profile(CharacterId::Crazy).unwrap(), before);
    let mut invalid = before.settings().clone();
    invalid.prompt_set = Some("Default".into());
    assert!(matches!(
        settings.save_profile(&before, invalid.clone()),
        Err(SettingsError::Validation(_))
    ));
    assert_eq!(settings.profile(CharacterId::Crazy).unwrap(), before);

    // A low-level or persisted configuration can still refer to a missing catalog.
    // Admission must independently reject it, not fall back to built-in prompts.
    neuromita::api::PresetApi::save_profile(CharacterId::Crazy, before.revision(), invalid)
        .unwrap();
    let result = app
        .presenter()
        .conversation
        .reply(CharacterId::Crazy, "Test prompt selection".into());
    assert!(matches!(
        result,
        Err(neuromita::presentation::PresenterError::Submit(
            SubmitError::PromptUnavailable(_)
        ))
    ));
    assert!(
        server.calls.try_recv().is_err(),
        "a missing catalog must not fall back to the built-in prompt"
    );
    app.shutdown().await.unwrap();
    server.shutdown().await;
}

#[tokio::test]
async fn factory_preset_is_saved_selected_generated_and_reloaded_through_presenters() {
    use neuromita::generation::{
        JsonPresetRepository, PresetCatalog, PresetCatalogError, PresetCredentials,
    };
    use neuromita::presentation::PresetsPresenter;
    struct Credentials;
    impl PresetCredentials for Credentials {
        fn get(&self, key: &str) -> Result<String, PresetCatalogError> {
            if key == "FIXTURE_GEMINI_KEY" {
                Ok("test-key".into())
            } else {
                Err(PresetCatalogError::MissingCredential(key.into()))
            }
        }
    }
    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let directory = std::env::temp_dir().join(format!("factory-sandbox-{}", Uuid::new_v4()));
    let setup = || {
        let mut config = ApplicationConfig::persistent_unconfigured(
            ResponseGenerator::new([
                Arc::new(GeminiProvider::new().unwrap()) as Arc<dyn GenerationProvider>
            ])
            .unwrap(),
            limits(),
            "127.0.0.1:0".parse().unwrap(),
            &directory,
        )
        .unwrap();
        config.presets = PresetCatalog::open(
            Default::default(),
            Arc::new(JsonPresetRepository::new(directory.join("presets.json"))),
            Arc::new(Credentials),
        )
        .unwrap();
        config
    };
    let app = ApplicationLifecycle::start(setup()).await.unwrap();
    let (id, _) = app.presenter().presets.create_unconfigured().unwrap();
    assert!(app.presenter().presets.require_configured(id).is_err());
    let mut template = PresetsPresenter::template("gemini").unwrap();
    template.endpoint = server.endpoint.clone();
    assert!(
        template
            .configure("fixture".into(), "".into(), "FIXTURE_GEMINI_KEY".into())
            .is_err()
    );
    assert!(PresetsPresenter::template("unknown").is_err());
    let record = template
        .configure(
            "factory fixture".into(),
            "test-model".into(),
            "FIXTURE_GEMINI_KEY".into(),
        )
        .unwrap();
    app.presenter().presets.update(id, record).unwrap();
    app.presenter()
        .settings
        .presets
        .active
        .set(Some(id))
        .unwrap();
    let request = app
        .presenter()
        .conversation
        .reply(CharacterId::Crazy, "factory path".into())
        .unwrap();
    let call = server.next().await;
    assert_eq!(call.body["generationConfig"]["maxOutputTokens"], 3000);
    call.respond.send(Reply::Text("factory response")).unwrap();
    assert!(matches!(
        finished(&request).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    app.shutdown().await.unwrap();
    let stored = std::fs::read_to_string(directory.join("presets.json")).unwrap();
    assert!(stored.contains("FIXTURE_GEMINI_KEY"));
    assert!(!stored.contains("test-key"));
    let reopened = ApplicationLifecycle::start(setup()).await.unwrap();
    assert_eq!(reopened.presenter().settings.presets.active.get(), Some(id));
    assert!(
        reopened
            .presenter()
            .conversation
            .snapshot(CharacterId::Crazy)
            .await
            .unwrap()
            .model
            .is_ok()
    );
    reopened.shutdown().await.unwrap();
    server.shutdown().await;
    std::fs::remove_dir_all(directory).unwrap();
}

#[tokio::test]
async fn every_builtin_character_has_an_owner_and_independent_context() {
    let _serial = CORE_TEST_MUTEX.lock().await;
    let server = GeminiServer::start().await;
    let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
        preset(&server.endpoint),
        ResponseGenerator::new([
            Arc::new(GeminiProvider::new().unwrap()) as Arc<dyn GenerationProvider>
        ])
        .unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    ))
    .await
    .unwrap();
    assert_eq!(
        app.presenter().conversation.characters().len(),
        CharacterId::ALL.len()
    );
    for id in CharacterId::ALL {
        let view = app
            .character(id)
            .unwrap()
            .get_context(app.at())
            .await
            .unwrap();
        assert_eq!(view.character_id, id);
        assert_eq!(view.state.accepted_replies, 0);
        assert_eq!(
            app.presenter()
                .settings
                .characters
                .for_character(id)
                .reply
                .get(),
            neuromita::settings::PresetSelection::Active
        );
    }
    app.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sandbox_reads_canonical_history_observes_external_requests_and_cancels_queue() {
    use neuromita::{settings::Volume, timeline::domain::MessageRole};
    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
        preset(&server.endpoint),
        ResponseGenerator::new([
            Arc::new(GeminiProvider::new().unwrap()) as Arc<dyn GenerationProvider>
        ])
        .unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    ))
    .await
    .unwrap();
    let sandbox = &app.presenter().conversation;
    assert_eq!(sandbox.characters(), &CharacterId::ALL);
    assert!(
        sandbox
            .snapshot(CharacterId::Crazy)
            .await
            .unwrap()
            .messages
            .is_empty()
    );

    let first = sandbox
        .reply(CharacterId::Crazy, "sandbox input".into())
        .unwrap();
    let call = server.next().await;
    let queued = sandbox
        .reply(CharacterId::Crazy, "cancel before generation".into())
        .unwrap();
    shown(&app.presenter().chat, queued.id(), false).await;
    assert_eq!(
        sandbox.cancel(queued.id()).unwrap(),
        CancelResult::Cancelled
    );
    assert!(matches!(
        finished(&queued).await.state,
        RequestState::Cancelled
    ));
    let before = sandbox.snapshot(CharacterId::Crazy).await.unwrap();
    assert!(
        before
            .messages
            .iter()
            .all(|message| message.role != MessageRole::Assistant)
    );
    assert_eq!(before.messages.len(), 2);
    assert!(
        sandbox
            .snapshot(CharacterId::Kind)
            .await
            .unwrap()
            .messages
            .is_empty()
    );

    call.respond
        .send(Reply::Text("accepted sandbox answer"))
        .unwrap();
    assert!(matches!(
        finished(&first).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    shown(&app.presenter().chat, first.id(), true).await;
    let after = sandbox.snapshot(CharacterId::Crazy).await.unwrap();
    assert_eq!(
        after
            .messages
            .iter()
            .filter(|m| m.content == "accepted sandbox answer")
            .count(),
        1
    );
    assert_eq!(after.state.accepted_replies, 1);
    assert!(
        after
            .messages
            .iter()
            .any(|m| m.request_id == Some(first.id()))
    );
    assert_eq!(after.model.as_deref().unwrap(), "test-model");
    assert!(
        after
            .messages
            .iter()
            .all(|m| m.sequence <= after.at.through)
    );

    let mut settings = sandbox.observe_settings().unwrap();
    sandbox.set_volume(Volume::new(27).unwrap()).unwrap();
    settings.changed().await.unwrap();
    assert_eq!(
        sandbox
            .snapshot(CharacterId::Crazy)
            .await
            .unwrap()
            .settings
            .values
            .voice
            .volume
            .get(),
        27
    );

    let external = ChatApi::reply(ReplyRequest::new(
        CharacterId::Kind,
        ChatApi::publish_message(
            CharacterId::Kind,
            UserInput::new("external input".into()).unwrap(),
        )
        .unwrap(),
        RequestSource::Client(Uuid::new_v4()),
    ))
    .unwrap();
    let call = server.next().await;
    shown(&app.presenter().chat, external.id(), false).await;
    assert!(
        sandbox
            .snapshot(CharacterId::Kind)
            .await
            .unwrap()
            .requests
            .requests
            .iter()
            .any(|r| r.metadata.id == external.id())
    );
    call.respond
        .send(Reply::Text("external accepted answer"))
        .unwrap();
    finished(&external).await;
    let kind = sandbox.snapshot(CharacterId::Kind).await.unwrap();
    assert!(
        kind.messages
            .iter()
            .any(|m| m.content == "external accepted answer")
    );
    assert!(
        !kind
            .messages
            .iter()
            .any(|m| m.content == "accepted sandbox answer")
    );
    app.shutdown().await.unwrap();
    server.shutdown().await;
}

#[derive(Debug)]
struct Call {
    path: String,
    body: Value,
    respond: oneshot::Sender<Reply>,
}

#[derive(Debug)]
enum Reply {
    Text(&'static str),
    Structured(&'static str),
    Status(u16),
}

struct GeminiServer {
    endpoint: String,
    calls: mpsc::UnboundedReceiver<Call>,
    stop: CancellationToken,
    task: JoinHandle<()>,
}

impl GeminiServer {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/v1beta/", listener.local_addr().unwrap());
        let (send, calls) = mpsc::unbounded_channel();
        let stop = CancellationToken::new();
        let server_stop = stop.clone();
        let task = tokio::spawn(async move {
            let mut clients = JoinSet::new();
            loop {
                tokio::select! {
                    _ = server_stop.cancelled() => break,
                    connection = listener.accept() => {
                        let (stream, _) = connection.unwrap();
                        clients.spawn(serve(stream, send.clone()));
                    }
                    result = clients.join_next(), if !clients.is_empty() => {
                        result.unwrap().unwrap();
                    }
                }
            }
            clients.abort_all();
            while clients.join_next().await.is_some() {}
        });
        Self {
            endpoint,
            calls,
            stop,
            task,
        }
    }

    async fn next(&mut self) -> Call {
        timeout(Duration::from_secs(10), self.calls.recv())
            .await
            .unwrap()
            .unwrap()
    }
    async fn shutdown(self) {
        self.stop.cancel();
        self.task.await.unwrap();
    }
}

async fn serve(mut stream: TcpStream, calls: mpsc::UnboundedSender<Call>) {
    let mut bytes = Vec::new();
    let boundary;
    loop {
        let mut chunk = [0; 4096];
        let count = stream.read(&mut chunk).await.unwrap();
        if count == 0 {
            return;
        }
        bytes.extend_from_slice(&chunk[..count]);
        if let Some(index) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
            boundary = index + 4;
            break;
        }
        assert!(bytes.len() < 64 * 1024);
    }
    let header = std::str::from_utf8(&bytes[..boundary]).unwrap();
    let path = header.lines().next().unwrap().to_owned();
    let size: usize = header
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse().unwrap())
        })
        .unwrap();
    assert!(!header.to_ascii_lowercase().contains("x-goog-api-key:"));
    assert!(!header.to_ascii_lowercase().contains("authorization:"));
    assert!(path.contains(":generateContent?key=test-key "));
    while bytes.len() < boundary + size {
        let mut chunk = [0; 4096];
        let count = stream.read(&mut chunk).await.unwrap();
        if count == 0 {
            return;
        }
        bytes.extend_from_slice(&chunk[..count]);
    }
    let body = serde_json::from_slice(&bytes[boundary..boundary + size]).unwrap();
    let (respond, response) = oneshot::channel();
    calls
        .send(Call {
            path,
            body,
            respond,
        })
        .unwrap();
    let Ok(response) = response.await else {
        return;
    };
    let (status, body) = match response {
        Reply::Text(text) => (200, json!({"candidates":[{"content":{"role":"model","parts":[{"text":"private reasoning","thought":true},{"text":json!({"segments":[{"text":text}]}).to_string()}]},"finishReason":"STOP"}]}).to_string()),
        Reply::Structured(text) => (200, json!({"candidates":[{"content":{"role":"model","parts":[{"text":text}]},"finishReason":"STOP"}]}).to_string()),
        Reply::Status(status) => (status, "{}".to_owned()),
    };
    let response = format!(
        "HTTP/1.1 {status} Result\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
}

fn preset(endpoint: &str) -> GenerationPreset {
    let settings = GenerationSettings::new(0.7, 512, Duration::from_secs(10)).unwrap();
    GenerationPreset::new(ProviderTemplate::Gemini(
        GeminiTemplate::new(endpoint, "test-model", "test-key", settings).unwrap(),
    ))
}

// These tests exercise Gemini's responseSchema wire contract without function declarations.
fn schema_preset(endpoint: &str) -> GenerationPreset {
    use neuromita::generation::{gemini::GeminiRequestOptions, parameter_schema};
    let mut parameters = parameter_schema::for_model("gemini", "test-model").unwrap();
    parameters.support_overrides.structured_output = Some(true);
    parameters.support_overrides.tools_native = Some(false);
    let settings = GenerationSettings::new(0.7, 512, Duration::from_secs(10)).unwrap();
    let template = GeminiTemplate::new(endpoint, "test-model", "test-key", settings)
        .unwrap()
        .with_options(GeminiRequestOptions {
            parameters: Some(parameters),
            ..Default::default()
        })
        .unwrap();
    GenerationPreset::new(ProviderTemplate::Gemini(template))
}

fn limits() -> RuntimeLimits {
    RuntimeLimits {
        request_queue: NonZeroUsize::new(2).unwrap(),
        discovery_buffer: NonZeroUsize::new(32).unwrap(),
        character_commands: NonZeroUsize::new(16).unwrap(),
        presenter_updates: NonZeroUsize::new(32).unwrap(),
        retained_finished: NonZeroUsize::new(20).unwrap(),
    }
}

struct CheckedProvider(GeminiProvider);

impl GenerationProvider for CheckedProvider {
    fn kind(&self) -> neuromita::generation::ProviderKind {
        neuromita::generation::ProviderKind::Gemini
    }

    fn generate(
        &self,
        context: neuromita::generation::GenerationInput,
        template: ProviderTemplate,
    ) -> neuromita::generation::ProviderFuture<'_> {
        Box::pin(async move {
            assert_ne!(
                context
                    .view
                    .messages()
                    .last()
                    .map(|message| message.content.as_str())
                    .unwrap_or(""),
                "panic provider",
                "injected provider panic"
            );
            self.0.generate(context, template).await
        })
    }
}

async fn finished(handle: &RequestHandle) -> Arc<neuromita::request::RequestSnapshot> {
    timeout(Duration::from_secs(10), handle.wait())
        .await
        .unwrap_or_else(|_| panic!("request did not finish: {:?}", handle.snapshot()))
        .unwrap()
}

async fn shown(presenter: &ChatPresenter, id: RequestId, terminal: bool) {
    timeout(Duration::from_secs(10), async {
        let mut model = presenter.observe();
        loop {
            let present = {
                model.borrow_and_update().requests.iter().any(|row| {
                    row.metadata.id == id && (!terminal || row.snapshot.state.is_terminal())
                })
            };
            if present {
                return;
            }
            model.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
}

fn memory_reference(id: Uuid) -> String {
    format!("m{:08x}", id.as_u128() as u32)
}

fn user_texts(body: &Value) -> Vec<&str> {
    body["contents"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["role"] == "user")
        .map(|item| item["parts"][0]["text"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn conversation_retry_reuses_input_event_and_rejects_duplicate_or_stale_attempts() {
    use neuromita::{
        presentation::{ConversationError, PresenterError},
        prompts::PromptCatalog,
        request::TurnIntent,
        timeline::domain::EventKind,
    };

    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let root = std::env::temp_dir().join(format!("neuromita-retry-prompt-{}", Uuid::new_v4()));
    let set = root.join("Crazy/Default");
    std::fs::create_dir_all(&set).unwrap();
    std::fs::write(set.join("config.json"), "{}").unwrap();
    std::fs::write(
        set.join("main_template.txt"),
        "[<init.script>]\nTest prompt",
    )
    .unwrap();
    std::fs::write(
        set.join("init.script"),
        "SEED_MEMORY High | The player likes tea\n",
    )
    .unwrap();
    let config = ApplicationConfig::minimal(
        preset(&server.endpoint),
        ResponseGenerator::new([
            Arc::new(GeminiProvider::new().unwrap()) as Arc<dyn GenerationProvider>
        ])
        .unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    )
    .with_prompt_catalog(PromptCatalog::new(&root));
    let app = ApplicationLifecycle::start(config).await.unwrap();
    let conversation = &app.presenter().conversation;
    let source = conversation
        .reply(CharacterId::Crazy, "Retry me".into())
        .unwrap();
    let original = source.snapshot().metadata.intent;
    let call = server.next().await;
    call.respond.send(Reply::Status(400)).unwrap();
    assert!(matches!(
        finished(&source).await.state,
        RequestState::Finished(RequestOutcome::TextGenerationFailed(_))
    ));
    shown(&app.presenter().chat, source.id(), true).await;
    let before = conversation.snapshot(CharacterId::Crazy).await.unwrap();
    let user_ids = before
        .messages
        .iter()
        .filter(|message| message.kind == EventKind::PlayerMessage)
        .map(|message| message.event_id)
        .collect::<Vec<_>>();
    assert_eq!(user_ids.len(), 1);
    assert_eq!(original, TurnIntent::Reply(user_ids[0]));

    let retry = conversation
        .retry_failed(CharacterId::Crazy, source.id())
        .await
        .unwrap();
    assert_ne!(retry.id(), source.id());
    assert_eq!(retry.snapshot().metadata.intent, original);
    assert!(matches!(
        conversation
            .retry_failed(CharacterId::Crazy, source.id())
            .await,
        Err(ConversationError::Presenter(
            PresenterError::RetryAlreadyUsed
        ))
    ));
    let call = server.next().await;
    assert_eq!(user_texts(&call.body), ["Retry me"]);
    call.respond.send(Reply::Text("Recovered reply")).unwrap();
    assert!(matches!(
        finished(&retry).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    shown(&app.presenter().chat, retry.id(), true).await;
    let after = conversation.snapshot(CharacterId::Crazy).await.unwrap();
    let after_ids = after
        .messages
        .iter()
        .filter(|message| message.kind == EventKind::PlayerMessage)
        .map(|message| message.event_id)
        .collect::<Vec<_>>();
    assert_eq!(
        after_ids, user_ids,
        "retry must not append another user event"
    );
    assert!(matches!(
        conversation
            .retry_failed(CharacterId::Crazy, retry.id())
            .await,
        Err(ConversationError::Presenter(
            PresenterError::RetryUnavailable
        ))
    ));

    let other = conversation
        .reply(CharacterId::Crazy, "Will be superseded".into())
        .unwrap();
    let call = server.next().await;
    call.respond.send(Reply::Status(400)).unwrap();
    assert!(matches!(
        finished(&other).await.state,
        RequestState::Finished(RequestOutcome::TextGenerationFailed(_))
    ));
    shown(&app.presenter().chat, other.id(), true).await;
    let old_head = app.at();
    let old_selection = *conversation.observe_selection().unwrap().borrow();
    ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("newer input".into()).unwrap(),
    )
    .unwrap();
    let guarded = ChatApi::reply(
        ReplyRequest::new(CharacterId::Crazy, user_ids[0], RequestSource::Presenter)
            .expect_timeline(neuromita::request::TimelineFence {
                at: old_head,
                selection: old_selection,
            }),
    );
    assert!(matches!(guarded, Err(SubmitError::StaleTimeline)));

    assert!(matches!(
        conversation
            .retry_failed(CharacterId::Crazy, other.id())
            .await,
        Err(ConversationError::RetrySuperseded)
    ));
    app.shutdown().await.unwrap();
    server.shutdown().await;
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn conflicting_prompt_seed_preserves_retained_memory_and_reaches_provider() {
    use neuromita::{
        memory::{MemoryCommand, MemoryId, MemoryKind, MemoryPriority, MemoryRecord},
        prompts::PromptCatalog,
    };

    const CONTENT: &str = "Synthetic retained memory";
    const LOCKED: &str = "Protected lookup record";
    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let root = std::env::temp_dir().join(format!("neuromita-seed-conflict-{}", Uuid::new_v4()));
    for character in [CharacterId::Crazy, CharacterId::Cappie] {
        let set = root.join(character.as_str()).join("Default");
        std::fs::create_dir_all(&set).unwrap();
        std::fs::write(set.join("config.json"), "{}").unwrap();
        std::fs::write(set.join("main_template.txt"), "[<init.script>]\nFixture").unwrap();
        std::fs::write(
            set.join("init.script"),
            format!("SEED_MEMORY High | Earlier declaration\nSEED_RAG_MEMORY High | {CONTENT}\nSEED_RAG_MEMORY High | {LOCKED}\n"),
        )
        .unwrap();
    }
    let config = ApplicationConfig::minimal(
        preset(&server.endpoint),
        ResponseGenerator::new([
            Arc::new(GeminiProvider::new().unwrap()) as Arc<dyn GenerationProvider>
        ])
        .unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    )
    .with_prompt_catalog(PromptCatalog::new(&root));
    let app = ApplicationLifecycle::start(config).await.unwrap();
    let api = app.presenter();
    let clean = api
        .conversation
        .reply(CharacterId::Crazy, "Clean memory".into())
        .unwrap();
    server
        .next()
        .await
        .respond
        .send(Reply::Text("Accepted"))
        .unwrap();
    assert!(matches!(
        finished(&clean).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    let clean_memory = api.characters.memories(CharacterId::Crazy).await.unwrap();
    assert_eq!(clean_memory.records().len(), 3);
    assert!(
        clean_memory
            .records()
            .iter()
            .any(|record| record.content == CONTENT && record.kind == MemoryKind::RagOnly)
    );

    let character = CharacterId::Cappie;
    let empty = api.characters.memories(character).await.unwrap();
    let mut locked = MemoryRecord::fact(MemoryId::new(), MemoryPriority::Normal, LOCKED);
    locked.kind = MemoryKind::RagOnly;
    locked.protected = true;
    let retained = api
        .characters
        .edit_memories(
            character,
            empty,
            vec![
                MemoryCommand::Add {
                    priority: MemoryPriority::Normal,
                    content: CONTENT.into(),
                },
                MemoryCommand::ImportRecord { record: locked },
            ],
        )
        .await
        .unwrap()
        .snapshot;
    let request = api
        .conversation
        .reply(character, "Retained memory".into())
        .unwrap();
    server
        .next()
        .await
        .respond
        .send(Reply::Text("Accepted"))
        .unwrap();
    assert!(matches!(
        finished(&request).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    let after = api.characters.memories(character).await.unwrap();
    assert_eq!(after.records().len(), 3);
    for saved in retained.records() {
        assert!(after.records().contains(saved));
    }
    assert!(
        after
            .records()
            .iter()
            .any(|r| r.content == "Earlier declaration")
    );
    app.shutdown().await.unwrap();
    server.shutdown().await;
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(feature = "rune-ui")]
#[tokio::test]
async fn group_retry_projects_cappie_reply_without_republishing_player_input() {
    use neuromita::presentation::{ChatRoster, GroupPhase};
    use neuromita::timeline::domain::EventKind;

    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
        preset(&server.endpoint),
        ResponseGenerator::new([
            Arc::new(GeminiProvider::new().unwrap()) as Arc<dyn GenerationProvider>
        ])
        .unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    ))
    .await
    .unwrap();
    let api = app.presenter();
    let scope = api
        .selection
        .select_roster(
            api.selection.snapshot(),
            ChatRoster::new([CharacterId::Crazy, CharacterId::Cappie]).unwrap(),
        )
        .await
        .unwrap();
    let mut turns = api.speech_chat.observe_group();
    api.speech_chat
        .send(scope.selection, "Shared player input".into())
        .await
        .unwrap();
    server
        .next()
        .await
        .respond
        .send(Reply::Text("Crazy answer"))
        .unwrap();
    server
        .next()
        .await
        .respond
        .send(Reply::Structured(r#"{"segments":["#))
        .unwrap();
    let failed = timeout(
        Duration::from_secs(10),
        turns.wait_for(|turn| turn.as_ref().is_some_and(|turn| !turn.busy())),
    )
    .await
    .unwrap()
    .unwrap()
    .clone()
    .unwrap();
    assert_eq!(failed.speaker, CharacterId::Cappie);
    assert!(matches!(failed.phase, GroupPhase::Failed(_)));
    assert!(failed.retryable);

    api.speech_chat
        .retry_group(scope.selection, failed.attempt)
        .await
        .unwrap();
    let retry = server.next().await;
    let context = user_texts(&retry.body);
    assert_eq!(
        context
            .iter()
            .filter(|text| text.ends_with("Shared player input"))
            .count(),
        1
    );
    assert!(context.iter().any(|text| text.ends_with("Crazy answer")));
    retry.respond.send(Reply::Text("Cappie answer")).unwrap();
    let complete = timeout(
        Duration::from_secs(10),
        turns.wait_for(|turn| {
            turn.as_ref()
                .is_some_and(|turn| turn.attempt != failed.attempt && !turn.busy())
        }),
    )
    .await
    .unwrap()
    .unwrap()
    .clone()
    .unwrap();
    assert_eq!(complete.input, failed.input);
    assert_eq!(complete.speaker, CharacterId::Cappie);
    assert!(matches!(complete.phase, GroupPhase::Completed));
    let completed_request = complete.request.unwrap();
    let group = api
        .conversation
        .snapshot_scope(scope, Some(complete))
        .await
        .unwrap();
    let player_events: Vec<_> = group
        .messages
        .iter()
        .filter(|message| message.kind == EventKind::PlayerMessage)
        .map(|message| message.event_id)
        .collect();
    assert_eq!(player_events, [failed.input]);
    let replies: Vec<_> = group
        .messages
        .iter()
        .filter(|message| message.kind == EventKind::CharacterMessage)
        .collect();
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[0].content, "Crazy answer");
    assert_eq!(replies[1].content, "Cappie answer");
    assert_eq!(replies[1].request_id, Some(completed_request));
    assert!(server.calls.try_recv().is_err());
    app.shutdown().await.unwrap();
    server.shutdown().await;
}

#[cfg(feature = "sqlite-system")]
#[tokio::test]
async fn external_timeline_changes_cancel_running_and_queued_requests() {
    use neuromita::timeline::{
        TimelineConfig,
        domain::{BranchId, EventDraft, EventKind, SessionId, TimelineRepository},
        selection::TimelineSelectionRepository,
        storage::SqliteTimelineRepository,
    };

    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let database = std::env::temp_dir().join(format!("neuromita-external-{}.db", Uuid::new_v4()));
    let branch = BranchId::new();
    let mut config = ApplicationConfig::minimal(
        preset(&server.endpoint),
        ResponseGenerator::new([
            Arc::new(GeminiProvider::new().unwrap()) as Arc<dyn GenerationProvider>
        ])
        .unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    );
    config.timeline = TimelineConfig::Sqlite {
        database: database.clone(),
        session: SessionId::new(),
        root: branch,
    };
    let app = ApplicationLifecycle::start(config).await.unwrap();
    let conversation = &app.presenter().conversation;
    let mut external = SqliteTimelineRepository::open(&database).unwrap();
    let selection = external.selection().unwrap().unwrap();

    let running = conversation
        .reply(CharacterId::Crazy, "before reset".into())
        .unwrap();
    let blocked = server.next().await;
    let queued = conversation
        .reply(CharacterId::Crazy, "in queue".into())
        .unwrap();
    let unaffected = conversation
        .reply(CharacterId::Kind, "other character".into())
        .unwrap();
    let other = server.next().await;
    let before_reset = external.branch(branch).unwrap().head_sequence;
    let mut reset = EventDraft::new(EventKind::CharacterContextReset);
    reset.observers.insert(CharacterId::Crazy);
    external
        .append(
            branch,
            before_reset,
            "external-reset",
            json!({}),
            vec![reset],
        )
        .unwrap();
    for handle in [&running, &queued] {
        let snapshot = finished(handle).await;
        assert!(matches!(snapshot.state, RequestState::Cancelled));
        assert_eq!(snapshot.cancel_reason, Some(CancelReason::ContextChanged));
    }
    assert!(!unaffected.snapshot().is_resolved());
    other.respond.send(Reply::Text("still running")).unwrap();
    assert!(matches!(
        finished(&unaffected).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    drop(blocked);

    let stale = conversation
        .reply(CharacterId::Crazy, "before selection".into())
        .unwrap();
    let blocked = server.next().await;
    let updated = external.select_branch(branch, Some(selection)).unwrap();
    let snapshot = finished(&stale).await;
    assert!(matches!(snapshot.state, RequestState::Cancelled));
    assert_eq!(snapshot.cancel_reason, Some(CancelReason::SelectionChanged));
    assert_eq!(*conversation.observe_selection().unwrap().borrow(), updated);
    drop(blocked);

    let fresh = conversation
        .reply(CharacterId::Crazy, "after selection".into())
        .unwrap();
    server
        .next()
        .await
        .respond
        .send(Reply::Text("new generation"))
        .unwrap();
    assert!(matches!(
        finished(&fresh).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    assert_eq!(
        external
            .world(branch)
            .unwrap()
            .iter()
            .filter(|fact| fact.draft.kind == EventKind::PlayerMessage)
            .count(),
        5
    );
    app.shutdown().await.unwrap();
    server.shutdown().await;
    for suffix in ["", "-shm", "-wal"] {
        let _ = std::fs::remove_file(format!("{}{}", database.display(), suffix));
    }
}

#[tokio::test]
async fn accepted_regenerate_preview_binds_canonical_reply_and_rejects_stale_or_foreign_targets() {
    use neuromita::{
        presentation::ConversationError, request::TimelineFence, timeline::domain::EventKind,
    };

    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
        preset(&server.endpoint),
        ResponseGenerator::new([
            Arc::new(GeminiProvider::new().unwrap()) as Arc<dyn GenerationProvider>
        ])
        .unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    ))
    .await
    .unwrap();
    let conversation = &app.presenter().conversation;
    let request = conversation
        .reply(CharacterId::Crazy, "Canonical regenerate input".into())
        .unwrap();
    let call = server.next().await;
    call.respond.send(Reply::Text("Accepted answer")).unwrap();
    assert!(matches!(
        finished(&request).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    shown(&app.presenter().chat, request.id(), true).await;

    let before = conversation.snapshot(CharacterId::Crazy).await.unwrap();
    let user = before
        .messages
        .iter()
        .find(|message| message.kind == EventKind::PlayerMessage)
        .unwrap()
        .event_id;
    let accepted = before
        .messages
        .iter()
        .find(|message| {
            message.kind == EventKind::CharacterMessage && message.request_id == Some(request.id())
        })
        .unwrap()
        .event_id;
    let fence = TimelineFence {
        at: before.at,
        selection: before.selection,
    };

    let preview = conversation
        .preview_regenerate(CharacterId::Crazy, accepted, fence)
        .await
        .unwrap();
    assert_eq!(preview.character(), CharacterId::Crazy);
    assert_eq!(preview.accepted_message(), accepted);
    assert_eq!(preview.accepted_request(), request.id());
    assert_eq!(preview.original_input(), user);
    assert_eq!(preview.timeline_fence(), fence);
    assert_eq!(preview.visible_downstream(), 0);
    assert!(matches!(
        conversation
            .preview_regenerate(CharacterId::Kind, accepted, fence)
            .await,
        Err(ConversationError::RegenerateUnavailable)
    ));
    assert!(matches!(
        conversation
            .preview_regenerate(
                CharacterId::Crazy,
                neuromita::timeline::EventId::new(),
                fence
            )
            .await,
        Err(ConversationError::RegenerateUnavailable)
    ));

    ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("Later message".into()).unwrap(),
    )
    .unwrap();
    assert!(matches!(
        conversation
            .preview_regenerate(CharacterId::Crazy, accepted, fence)
            .await,
        Err(ConversationError::StalePreview)
    ));
    let after = conversation.snapshot(CharacterId::Crazy).await.unwrap();
    let new_fence = TimelineFence {
        at: after.at,
        selection: after.selection,
    };
    let renewed = conversation
        .preview_regenerate(CharacterId::Crazy, accepted, new_fence)
        .await
        .unwrap();
    assert_eq!(renewed.visible_downstream(), 1);
    assert_eq!(renewed.original_input(), user);
    assert_eq!(
        after
            .messages
            .iter()
            .filter(|message| message.event_id == user)
            .count(),
        1
    );
    assert_eq!(after.messages.len(), before.messages.len() + 1);

    let selected_again = app
        .select_timeline_branch(after.selection.branch_id, after.selection)
        .unwrap();
    assert_ne!(selected_again.generation, after.selection.generation);
    assert!(matches!(
        conversation
            .preview_regenerate(CharacterId::Crazy, accepted, new_fence)
            .await,
        Err(ConversationError::StalePreview)
    ));
    let reselection_fence = TimelineFence {
        at: after.at,
        selection: selected_again,
    };
    assert_eq!(
        conversation
            .preview_regenerate(CharacterId::Crazy, accepted, reselection_fence)
            .await
            .unwrap()
            .original_input(),
        user
    );

    let second = conversation
        .reply(CharacterId::Crazy, "A newer accepted turn".into())
        .unwrap();
    server
        .next()
        .await
        .respond
        .send(Reply::Text("Newer accepted answer"))
        .unwrap();
    assert!(matches!(
        finished(&second).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    shown(&app.presenter().chat, second.id(), true).await;
    let later = conversation.snapshot(CharacterId::Crazy).await.unwrap();
    assert!(matches!(
        conversation
            .preview_regenerate(
                CharacterId::Crazy,
                accepted,
                TimelineFence {
                    at: later.at,
                    selection: later.selection,
                }
            )
            .await,
        Err(ConversationError::RegenerateUnavailable)
    ));

    app.shutdown().await.unwrap();
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn presenter_to_provider_observation_cancellation_and_commit() {
    let _serial = CORE_TEST_MUTEX.lock().await;
    assert!(matches!(
        ChatApi::observe_requests(),
        Err(SubmitError::Uninitialized | SubmitError::Stopped)
    ));
    let mut server = GeminiServer::start().await;
    let preset = schema_preset(&server.endpoint);
    let provider: Arc<dyn GenerationProvider> =
        Arc::new(CheckedProvider(GeminiProvider::new().unwrap()));
    let config = ApplicationConfig::minimal(
        preset.clone(),
        ResponseGenerator::new([provider]).unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    );
    let app = ApplicationLifecycle::start(config).await.unwrap();
    let presenter = &app.presenter().chat;
    assert!(presenter.reply(CharacterId::Crazy, " ".into()).is_err());

    let first = presenter.reply(CharacterId::Crazy, "first".into()).unwrap();
    let first_call = server.next().await;
    assert_eq!(
        first_call.path,
        "POST /v1beta/models/test-model:generateContent?key=test-key HTTP/1.1"
    );
    assert_eq!(user_texts(&first_call.body), ["first"]);
    assert_eq!(first_call.body["generationConfig"]["candidateCount"], 1);
    assert_eq!(
        first_call.body["generationConfig"]["responseMimeType"],
        "application/json"
    );
    assert_eq!(
        first_call.body["generationConfig"]["responseSchema"]["required"],
        json!(["segments", "secret_exposed"])
    );
    assert!(
        first_call.body["systemInstruction"]["parts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|part| part["text"]
                .as_str()
                .is_some_and(|text| text.contains("Безумная Мита")))
    );

    let queued = presenter
        .reply(CharacterId::Crazy, "never starts".into())
        .unwrap();
    let running_cancel = presenter
        .reply(CharacterId::Crazy, "cancel during generation".into())
        .unwrap();
    assert!(matches!(
        presenter.reply(CharacterId::Crazy, "queue overflow".into()),
        Err(neuromita::presentation::PresenterError::Submit(
            SubmitError::QueueFull
        ))
    ));
    assert_eq!(queued.cancel(), CancelResult::Cancelled);
    assert!(matches!(
        finished(&queued).await.state,
        RequestState::Cancelled
    ));
    assert_eq!(
        app.character(CharacterId::Crazy)
            .unwrap()
            .state()
            .await
            .unwrap()
            .accepted_replies,
        0
    );

    let external = ChatApi::reply(ReplyRequest::new(
        CharacterId::Kind,
        neuromita::api::ChatApi::publish_message(
            CharacterId::Kind,
            UserInput::new("external client".into()).unwrap(),
        )
        .unwrap(),
        RequestSource::Client(Uuid::new_v4()),
    ))
    .unwrap();
    let external_call = server.next().await;
    assert_eq!(user_texts(&external_call.body), ["external client"]);
    shown(presenter, external.id(), false).await;
    external_call
        .respond
        .send(Reply::Text("kind reply"))
        .unwrap();
    assert!(matches!(
        finished(&external).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    shown(presenter, external.id(), true).await;
    assert!(matches!(
        first.snapshot().state,
        RequestState::Processing(_)
    ));

    first_call.respond.send(Reply::Text("first reply")).unwrap();
    let first_result = finished(&first).await;
    match &first_result.state {
        RequestState::Finished(RequestOutcome::Success(response)) => {
            assert_eq!(&*response.text, "first reply")
        }
        state => panic!("unexpected state: {state:?}"),
    }
    assert!(matches!(first.cancel(), CancelResult::AlreadyFinished));
    let mut late_observer = first.observe();
    assert!(
        late_observer
            .next()
            .await
            .unwrap()
            .unwrap()
            .state
            .is_terminal()
    );
    assert!(late_observer.next().await.unwrap().is_none());

    let cancelled_call = server.next().await;
    let cancelled_user = user_texts(&cancelled_call.body);
    assert_eq!(cancelled_user.len(), 5);
    assert_eq!(cancelled_user[0], "first");
    assert_eq!(cancelled_user[1], "never starts");
    assert!(cancelled_user[2].contains("cancel during generation"));
    assert!(cancelled_user[2].contains("на которое готовится текущий ответ"));
    assert_eq!(cancelled_user[3], "queue overflow");
    assert!(cancelled_user[4].contains("Текущая задача"));
    let contents = cancelled_call.body["contents"].as_array().unwrap();
    assert_eq!(contents.last().unwrap()["role"], "user");
    assert!(
        contents[5..contents.len() - 1]
            .iter()
            .all(|message| message["role"] == "model")
    );
    assert!(contents[5..contents.len() - 1].iter().any(|message| {
        message["parts"][0]["text"]
            .as_str()
            .is_some_and(|text| text.contains("[Current State]"))
    }));
    assert_eq!(cancelled_call.body["contents"][4]["role"], "model");
    assert_eq!(
        cancelled_call.body["contents"][4]["parts"][0]["text"],
        "first reply"
    );
    assert_eq!(running_cancel.cancel(), CancelResult::Requested);
    assert!(matches!(
        finished(&running_cancel).await.state,
        RequestState::Cancelled
    ));
    let _ = cancelled_call
        .respond
        .send(Reply::Text("must not be accepted"));
    assert_eq!(
        app.character(CharacterId::Crazy)
            .unwrap()
            .state()
            .await
            .unwrap()
            .accepted_replies,
        1
    );

    let failed = presenter
        .reply(CharacterId::Crazy, "HTTP failure".into())
        .unwrap();
    server
        .next()
        .await
        .respond
        .send(Reply::Status(400))
        .unwrap();
    assert!(matches!(
        finished(&failed).await.state,
        RequestState::Finished(RequestOutcome::TextGenerationFailed(_))
    ));

    let panicked = presenter
        .reply(CharacterId::Crazy, "panic provider".into())
        .unwrap();
    assert!(matches!(
        finished(&panicked).await.state,
        RequestState::Finished(RequestOutcome::InternalError(_))
    ));

    let next = presenter
        .reply(CharacterId::Crazy, "after failure".into())
        .unwrap();
    let next_call = server.next().await;
    assert!(!next_call.body.to_string().contains("must not be accepted"));
    assert!(next_call.body.to_string().contains("never starts"));
    assert!(next_call.body.to_string().contains("queue overflow"));
    next_call.respond.send(Reply::Text("second reply")).unwrap();
    assert!(matches!(
        finished(&next).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    shown(presenter, next.id(), true).await;
    assert_eq!(
        app.character(CharacterId::Crazy)
            .unwrap()
            .state()
            .await
            .unwrap()
            .accepted_replies,
        2
    );
    let events = app.timeline();
    let replies: Vec<_> = events
        .iter()
        .filter(|event| matches!(event.content, EventContent::CharacterReply { .. }))
        .collect();
    assert_eq!(replies.len(), 3);
    assert!(
        replies
            .iter()
            .any(|event| event.request_id == Some(first.id()))
    );
    assert!(events.iter().any(|event| {
        matches!(&event.content, EventContent::PlayerMessage { text } if text.as_ref() == "never starts")
    }));
    assert!(!events.iter().any(|event| {
        event.request_id == Some(queued.id())
            && matches!(event.content, EventContent::CharacterReply { .. })
    }));

    let interrupted = presenter
        .reply(CharacterId::Crazy, "stop application".into())
        .unwrap();
    let stopped_call = server.next().await;
    let pending = presenter
        .reply(CharacterId::Crazy, "stop pending".into())
        .unwrap();
    app.shutdown().await.unwrap();
    assert!(matches!(
        finished(&interrupted).await.state,
        RequestState::Cancelled
    ));
    assert!(matches!(
        finished(&pending).await.state,
        RequestState::Cancelled
    ));
    drop(stopped_call);
    assert!(matches!(
        ChatApi::observe_requests(),
        Err(SubmitError::Stopped)
    ));
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn accepted_structured_segments_keep_emotions_and_order_in_canonical_timeline() {
    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
    let config = ApplicationConfig::minimal(
        schema_preset(&server.endpoint),
        ResponseGenerator::new([provider]).unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    );
    let app = ApplicationLifecycle::start(config).await.unwrap();
    let first = app
        .presenter()
        .chat
        .reply(CharacterId::Crazy, "Hi".into())
        .unwrap();
    let incoming = server.next().await;
    assert!(incoming.body["generationConfig"]["responseSchema"]["properties"]
        ["segments"]["items"]["properties"]["emotions"].is_object());
    incoming.respond.send(Reply::Structured(
        r#"{"segments":[{"text":"Hello","emotions":["happy"]},{"text":"How are you?","emotions":["curious"]}]}"#,
    )).unwrap();
    let snapshot = finished(&first).await;
    let accepted = match &snapshot.state {
        RequestState::Finished(RequestOutcome::Success(response)) => response,
        other => panic!("unexpected state: {other:?}"),
    };
    assert_eq!(accepted.text.as_ref(), "Hello How are you?");
    assert_eq!(accepted.segments.len(), 2);
    assert_eq!(accepted.segments[0].emotions, ["happy"]);
    assert_eq!(accepted.segments[1].emotions, ["curious"]);

    let context = app
        .character(CharacterId::Crazy)
        .unwrap()
        .get_context(app.at())
        .await
        .unwrap();
    let last = context.view.provider_messages().last().cloned().unwrap();
    assert_eq!(last["content"][0]["text"], "Hello");
    assert_eq!(last["content"][0]["emotions"], json!(["happy"]));
    assert_eq!(last["content"][1]["text"], "How are you?");
    assert_eq!(last["content"][1]["emotions"], json!(["curious"]));
    assert_eq!(
        context.view.messages().last().unwrap().content,
        "Hello How are you?"
    );
    assert_eq!(
        context.view.messages().last().unwrap().event_id,
        accepted.event_id
    );

    let second = app
        .presenter()
        .chat
        .reply(CharacterId::Crazy, "Again".into())
        .unwrap();
    let followup = server.next().await;
    assert!(followup.body.to_string().contains("Hello\\nHow are you?"));
    followup.respond.send(Reply::Text("OK")).unwrap();
    assert!(matches!(
        finished(&second).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    app.shutdown().await.unwrap();
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn structured_state_deltas_apply_only_with_accepted_reply() {
    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
    let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
        schema_preset(&server.endpoint),
        ResponseGenerator::new([provider]).unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    ))
    .await
    .unwrap();
    let handle = app
        .presenter()
        .chat
        .reply(CharacterId::Crazy, "How do you feel?".into())
        .unwrap();
    let incoming = server.next().await;
    assert!(
        incoming.body["generationConfig"]["responseSchema"]["properties"]["attitude_change"]
            .is_object()
    );
    incoming.respond.send(Reply::Structured(
        r#"{"segments":[{"text":"I'm delighted!","emotions":["happy"]}],"attitude_change":1.25,"boredom_change":-2.0}"#
    )).unwrap();
    let snapshot = finished(&handle).await;
    assert!(matches!(
        snapshot.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    assert_eq!(app.at().through, 3); // input + message + state change in one guarded commit
    let state = app
        .character(CharacterId::Crazy)
        .unwrap()
        .state()
        .await
        .unwrap();
    assert_eq!(state.accepted_replies, 1);
    assert_eq!(state.attitude, 61.25);
    assert_eq!(state.boredom, 8.0);
    assert_eq!(state.stress, 5.0);
    let state_other = app
        .character(CharacterId::Kind)
        .unwrap()
        .state()
        .await
        .unwrap();
    assert_eq!(state_other.attitude, 60.0);
    app.shutdown().await.unwrap();
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn working_state_is_atomic_private_and_available_only_to_its_character() {
    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
    let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
        schema_preset(&server.endpoint),
        ResponseGenerator::new([provider]).unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    ))
    .await
    .unwrap();

    let first = app
        .presenter()
        .chat
        .reply(CharacterId::Crazy, "First".into())
        .unwrap();
    let call = server.next().await;
    assert!(
        call.body["generationConfig"]["responseSchema"]["properties"]["working_state"].is_object()
    );
    call.respond.send(Reply::Structured(
        r#"{"segments":[{"text":"I understand"}],"attitude_change":2,"working_state":{"focus":"Offer some tea","open_loops":["Ask about the cup"]}}"#
    )).unwrap();
    let first_snapshot = finished(&first).await;
    let accepted = match &first_snapshot.state {
        RequestState::Finished(RequestOutcome::Success(accepted)) => accepted,
        state => panic!("unexpected result: {state:?}"),
    };
    assert_eq!(accepted.effects.len(), 2);
    assert_eq!(accepted.state_after.attitude, 62.0);
    assert_eq!(app.at().through, 4); // User message + reply + two effects in one commit
    let state = app
        .character(CharacterId::Crazy)
        .unwrap()
        .get_context(app.at())
        .await
        .unwrap();
    assert_eq!(state.working_state.focus, "Offer some tea");
    assert_eq!(state.working_state.open_loops, ["Ask about the cup"]);
    assert_eq!(state.view.messages().len(), 2);
    assert!(state.view.world_events().is_empty());
    assert!(
        app.character(CharacterId::Kind)
            .unwrap()
            .get_context(app.at())
            .await
            .unwrap()
            .working_state
            .is_empty()
    );

    let second = app
        .presenter()
        .chat
        .reply(CharacterId::Crazy, "Continue".into())
        .unwrap();
    let call = server.next().await;
    assert!(call.body.to_string().contains("[WORKING STATE]"));
    assert!(call.body.to_string().contains("Offer some tea"));
    let contents = call.body["contents"].as_array().unwrap();
    assert_eq!(contents.last().unwrap()["role"], "user");
    assert_eq!(
        user_texts(&call.body)
            .iter()
            .filter(|text| **text == "Continue")
            .count(),
        1
    );
    call.respond.send(Reply::Text("All right")).unwrap();
    assert!(matches!(
        finished(&second).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    assert_eq!(
        app.character(CharacterId::Crazy)
            .unwrap()
            .get_context(app.at())
            .await
            .unwrap()
            .working_state
            .focus,
        "Offer some tea"
    );

    let third = app
        .presenter()
        .chat
        .reply(CharacterId::Crazy, "Clear".into())
        .unwrap();
    server
        .next()
        .await
        .respond
        .send(Reply::Structured(
            r#"{"segments":[{"text":"Done"}],"working_state":{}}"#,
        ))
        .unwrap();
    assert!(matches!(
        finished(&third).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    assert!(
        app.character(CharacterId::Crazy)
            .unwrap()
            .get_context(app.at())
            .await
            .unwrap()
            .working_state
            .is_empty()
    );

    let fourth = app
        .presenter()
        .chat
        .reply(CharacterId::Crazy, "After clear".into())
        .unwrap();
    let call = server.next().await;
    assert!(!call.body.to_string().contains("[WORKING STATE]"));
    call.respond.send(Reply::Text("OK")).unwrap();
    assert!(matches!(
        finished(&fourth).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));

    app.shutdown().await.unwrap();
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn typed_memories_are_atomic_and_visible_in_followup_context() {
    use neuromita::timeline::domain::MemoryPriority;

    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
    let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
        schema_preset(&server.endpoint),
        ResponseGenerator::new([provider]).unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    ))
    .await
    .unwrap();

    let add = app
        .presenter()
        .chat
        .reply(CharacterId::Crazy, "Remember this".into())
        .unwrap();
    let call = server.next().await;
    assert!(
        call.body["generationConfig"]["responseSchema"]["properties"]["memory_add"].is_object()
    );
    call.respond.send(Reply::Structured(
        r#"{"segments":[{"text":"I remember"}],"memory_add":["high|The player prefers tea", "low|The player mentioned milk"]}"#
    )).unwrap();
    let accepted = finished(&add).await;
    let response = match &accepted.state {
        RequestState::Finished(RequestOutcome::Success(response)) => response,
        state => panic!("unexpected result: {state:?}"),
    };
    assert_eq!(response.effects.len(), 2);
    assert_eq!(app.at().through, 4); // user + message + two independent memory facts
    let original_anchor = app.at();
    let mem = app
        .character(CharacterId::Crazy)
        .unwrap()
        .get_context(app.at())
        .await
        .unwrap()
        .memories;
    assert_eq!(mem.len(), 2);
    assert!(
        mem.iter()
            .any(|item| item.content.contains("tea") && item.priority == MemoryPriority::High)
    );
    assert!(
        app.character(CharacterId::Kind)
            .unwrap()
            .get_context(app.at())
            .await
            .unwrap()
            .memories
            .is_empty()
    );
    let tea = mem
        .iter()
        .find(|item| item.content.contains("tea"))
        .unwrap()
        .id;
    let milk = mem
        .iter()
        .find(|item| item.content.contains("milk"))
        .unwrap()
        .id;

    let second = app
        .presenter()
        .chat
        .reply(CharacterId::Crazy, "Consolidate".into())
        .unwrap();
    let call = server.next().await;
    assert!(call.body.to_string().contains("[LONG-TERM MEMORY]"));
    let tea_ref = memory_reference(tea.0);
    let milk_ref = memory_reference(milk.0);
    let prompt = call.body.to_string();
    for (id, label) in [(tea.0, &tea_ref), (milk.0, &milk_ref)] {
        assert!(prompt.contains(label));
        assert!(!prompt.contains(&id.to_string()));
    }
    let merged = serde_json::json!({
        "segments": [{"text":"Updated"}],
        "memory_merge": [format!("{tea_ref},{milk_ref}:The player prefers tea with milk")]
    })
    .to_string();
    call.respond
        .send(Reply::Structured(Box::leak(merged.into_boxed_str())))
        .unwrap();
    assert!(matches!(
        finished(&second).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    let now = app
        .character(CharacterId::Crazy)
        .unwrap()
        .get_context(app.at())
        .await
        .unwrap()
        .memories;
    assert_eq!(now.len(), 1);
    assert_eq!(now[0].id, tea);
    assert_eq!(now[0].content, "The player prefers tea with milk");
    let retained_after_merge = app
        .presenter()
        .characters
        .memories(CharacterId::Crazy)
        .await
        .unwrap();
    assert_eq!(retained_after_merge.records().len(), 2);
    assert_eq!(
        retained_after_merge
            .records()
            .iter()
            .find(|item| item.id == milk)
            .unwrap()
            .state,
        neuromita::memory::MemoryState::Deleted
    );
    let at_before_bad = app.at();

    let invalid = app
        .presenter()
        .chat
        .reply(CharacterId::Crazy, "Bad memory command".into())
        .unwrap();
    let call = server.next().await;
    let bad = serde_json::json!({
        "segments": [{"text":"Must not apply"}],
        "memory_add": ["critical|This must roll back"],
        "memory_update": [format!("{}|different",uuid::Uuid::new_v4())]
    })
    .to_string();
    call.respond
        .send(Reply::Structured(Box::leak(bad.into_boxed_str())))
        .unwrap();
    assert!(matches!(
        finished(&invalid).await.state,
        RequestState::Finished(RequestOutcome::InternalError(_))
    ));
    assert_eq!(app.at().through, at_before_bad.through + 1); // only the incoming player message
    assert_eq!(
        app.character(CharacterId::Crazy)
            .unwrap()
            .get_context(app.at())
            .await
            .unwrap()
            .memories,
        now
    );
    assert_eq!(
        app.character(CharacterId::Crazy)
            .unwrap()
            .get_context(original_anchor)
            .await
            .unwrap()
            .memories,
        mem
    );

    let delete = app
        .presenter()
        .chat
        .reply(CharacterId::Crazy, "Forget tea".into())
        .unwrap();
    let call = server.next().await;
    let delete_body =
        serde_json::json!({"segments":[{"text":"Forgotten"}],"memory_delete":[tea.0.to_string()]})
            .to_string();
    call.respond
        .send(Reply::Structured(Box::leak(delete_body.into_boxed_str())))
        .unwrap();
    assert!(matches!(
        finished(&delete).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    assert!(
        app.character(CharacterId::Crazy)
            .unwrap()
            .get_context(app.at())
            .await
            .unwrap()
            .memories
            .is_empty()
    );
    let retained_after_delete = app
        .presenter()
        .characters
        .memories(CharacterId::Crazy)
        .await
        .unwrap();
    assert_eq!(
        retained_after_delete
            .records()
            .iter()
            .find(|item| item.id == tea)
            .unwrap()
            .state,
        neuromita::memory::MemoryState::Deleted
    );

    app.shutdown().await.unwrap();
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn model_memory_settings_capture_policy_through_live_generation() {
    use neuromita::settings::{MemorySettings, SettingsApi};

    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
    let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
        preset(&server.endpoint),
        ResponseGenerator::new([provider]).unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    ))
    .await
    .unwrap();

    let settings = SettingsApi::snapshot::<MemorySettings>().unwrap().value;
    assert!(!settings.model_add_dedup_enabled);
    assert_eq!(settings.threshold_per_mille, 800);
    SettingsApi::edit::<MemorySettings>(|value| value.model_add_dedup_enabled = true).unwrap();

    let first = app
        .presenter()
        .chat
        .reply(CharacterId::Crazy, "Remember tea".into())
        .unwrap();
    let incoming = server.next().await;
    assert!(
        !incoming.body["tools"][0]["functionDeclarations"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        incoming.body["generationConfig"]
            .get("responseSchema")
            .is_none()
    );
    let schemas: Vec<Value> = incoming.body["systemInstruction"]["parts"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|part| {
            part["text"]
                .as_str()?
                .strip_prefix("Return only JSON conforming to this response schema:\n")
        })
        .map(|schema| serde_json::from_str(schema).unwrap())
        .collect();
    assert_eq!(schemas.len(), 1);
    assert!(schemas[0]["properties"]["memory_add"].is_object());
    let system = incoming.body["systemInstruction"]["parts"].to_string();
    assert!(!system.contains("[Current State]") && !system.contains("[First Encounter]"));
    let active = incoming.body["contents"].to_string();
    assert!(active.find("[Current State]").unwrap() < active.find("Remember tea").unwrap());
    assert_eq!(active.matches("[First Encounter]").count(), 1);
    assert!(!active.contains("Time since last message:"));
    assert_eq!(active.matches("[Current State]").count(), 1);
    assert!(active.contains("Responding character: Crazy"));
    assert!(active.contains("Latest speaker: Player"));
    assert!(active.contains("Message recipient: Crazy"));
    incoming.respond.send(Reply::Structured(
        r#"{"segments":[{"text":"saved"}],"memory_add":["normal|The player prefers jasmine tea"]}"#,
    )).unwrap();
    assert!(matches!(
        finished(&first).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    let before = app
        .character(CharacterId::Crazy)
        .unwrap()
        .get_context(app.at())
        .await
        .unwrap()
        .memories;
    assert_eq!(before.len(), 1);

    let second = app
        .presenter()
        .chat
        .reply(CharacterId::Crazy, "Again".into())
        .unwrap();
    let pending_provider_call = server.next().await;
    let system = pending_provider_call.body["systemInstruction"]["parts"].to_string();
    assert!(!system.contains("[First Encounter]"));
    let conversation: Vec<_> = pending_provider_call.body["contents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            (
                item["role"].as_str().unwrap(),
                item["parts"][0]["text"].as_str().unwrap(),
            )
        })
        .collect();
    assert!(!system.contains("[Current State]"));
    assert!(!system.contains("Принятых ответов:"));
    assert_eq!(
        &conversation[..2],
        &[("user", "Remember tea"), ("model", "saved")]
    );
    let [
        ("model", dialogue),
        ("model", time),
        ("model", memory),
        ("user", "Again"),
    ] = &conversation[2..]
    else {
        panic!("expected active context between history and current player input");
    };
    assert!(memory.starts_with("[LONG-TERM MEMORY]"));
    assert!(memory.contains("The player prefers jasmine tea"));
    assert!(dialogue.starts_with("[Current Dialogue Turn]"));
    assert!(time.starts_with("[Current State]"));
    let active = pending_provider_call.body["contents"].to_string();
    assert_eq!(active.matches("Time since last message:").count(), 1);
    assert!(!active.contains("Return behavior:"));
    assert_eq!(active.matches("[Current Dialogue Turn]").count(), 1);
    assert_eq!(active.matches("[Current State]").count(), 1);
    SettingsApi::edit::<MemorySettings>(|value| value.model_add_dedup_enabled = false).unwrap();
    pending_provider_call.respond.send(Reply::Structured(
        r#"{"segments":[{"text":"updated"}],"memory_add":["high|The player really prefers jasmine tea"]}"#,
    )).unwrap();
    assert!(matches!(
        finished(&second).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    let after_lexical = app
        .character(CharacterId::Crazy)
        .unwrap()
        .get_context(app.at())
        .await
        .unwrap()
        .memories;
    assert_eq!(
        after_lexical.len(),
        1,
        "model memory must dedup when enabled"
    );
    assert_eq!(after_lexical[0].id, before[0].id);
    assert_eq!(
        after_lexical[0].content,
        "The player really prefers jasmine tea"
    );

    let third = app
        .presenter()
        .chat
        .reply(CharacterId::Crazy, "Ordinary add".into())
        .unwrap();
    server.next().await.respond.send(Reply::Structured(
        r#"{"segments":[{"text":"another"}],"memory_add":["normal|The player always really prefers jasmine tea"]}"#,
    )).unwrap();
    assert!(matches!(
        finished(&third).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    let after_ordinary = app
        .character(CharacterId::Crazy)
        .unwrap()
        .get_context(app.at())
        .await
        .unwrap()
        .memories;
    assert_eq!(
        after_ordinary.len(),
        2,
        "disabled dedup must retain ordinary insert"
    );

    app.shutdown().await.unwrap();
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn memory_retrieval_is_bounded_and_duplicate_add_keeps_stable_identity() {
    use neuromita::timeline::domain::MemoryPriority;

    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
    let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
        preset(&server.endpoint),
        ResponseGenerator::new([provider]).unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    ))
    .await
    .unwrap();

    let first = app
        .presenter()
        .chat
        .reply(CharacterId::Crazy, "Save memories".into())
        .unwrap();
    let call = server.next().await;
    let mut facts: Vec<String> = (0..15)
        .map(|i| format!("critical|Unrelated historical artifact number {i}"))
        .collect();
    facts.push("low|The player prefers jasmine tea".to_owned());
    let response = json!({
        "segments": [{"text": "Saved"}],
        "memory_add": facts
    })
    .to_string();
    call.respond
        .send(Reply::Structured(Box::leak(response.into_boxed_str())))
        .unwrap();
    assert!(matches!(
        finished(&first).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    let all = app
        .character(CharacterId::Crazy)
        .unwrap()
        .get_context(app.at())
        .await
        .unwrap()
        .memories;
    assert_eq!(all.len(), 16);
    let tea = all
        .iter()
        .find(|record| record.content.contains("tea"))
        .unwrap();
    assert_eq!(tea.priority, MemoryPriority::Low);

    let second = app
        .presenter()
        .chat
        .reply(CharacterId::Crazy, "Tell me about jasmine tea".into())
        .unwrap();
    let call = server.next().await;
    let prompt = call.body.to_string();
    assert!(prompt.contains("[LONG-TERM MEMORY]"));
    assert!(prompt.contains(&memory_reference(tea.id.0)));
    assert!(!prompt.contains(&tea.id.0.to_string()));
    assert!(prompt.contains("The player prefers jasmine tea"));
    let visible = all
        .iter()
        .filter(|record| prompt.contains(&memory_reference(record.id.0)))
        .count();
    assert!(visible <= 12, "only bounded memory context is allowed");
    assert!(
        visible < all.len(),
        "not all memories may be sent to the provider"
    );
    let memory_block = call.body["contents"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|part| part["parts"][0]["text"].as_str())
        .find(|text| text.starts_with("[LONG-TERM MEMORY]"))
        .unwrap();
    assert!(memory_block.chars().count() <= 6_000);
    call.respond.send(Reply::Text("OK")).unwrap();
    assert!(matches!(
        finished(&second).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));

    let third = app
        .presenter()
        .chat
        .reply(CharacterId::Crazy, "Remember jasmine tea again".into())
        .unwrap();
    let call = server.next().await;
    call.respond.send(Reply::Structured(
        r#"{"segments":[{"text":"Already remembered"}],"memory_add":["critical|  the  PLAYER prefers jasmine TEA "]}"#
    )).unwrap();
    let accepted = finished(&third).await;
    let applied = match &accepted.state {
        RequestState::Finished(RequestOutcome::Success(response)) => response,
        state => panic!("unexpected result: {state:?}"),
    };
    assert_eq!(applied.effects.len(), 1);
    let after = app
        .character(CharacterId::Crazy)
        .unwrap()
        .get_context(app.at())
        .await
        .unwrap()
        .memories;
    assert_eq!(after.len(), 16);
    let same_tea = after.iter().find(|record| record.id == tea.id).unwrap();
    assert_eq!(same_tea.priority, MemoryPriority::Critical);
    assert_eq!(same_tea.content, tea.content);

    app.shutdown().await.unwrap();
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn invalid_working_state_is_rejected_before_acceptance() {
    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
    let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
        preset(&server.endpoint),
        ResponseGenerator::new([provider]).unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    ))
    .await
    .unwrap();
    let handle = app
        .presenter()
        .chat
        .reply(CharacterId::Crazy, "Try invalid".into())
        .unwrap();
    server.next().await.respond.send(Reply::Structured(
        r#"{"segments":[{"text":"Unsafe"}],"working_state":{"open_loops":["1","2","3","4","5","6","7"]}}"#
    )).unwrap();
    assert!(matches!(
        finished(&handle).await.state,
        RequestState::Finished(RequestOutcome::TextGenerationFailed(_))
    ));
    assert_eq!(app.at().through, 1);
    assert!(
        app.character(CharacterId::Crazy)
            .unwrap()
            .get_context(app.at())
            .await
            .unwrap()
            .working_state
            .is_empty()
    );
    app.shutdown().await.unwrap();
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unsupported_structured_effect_fails_without_committing_or_synthesizing() {
    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
    let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
        preset(&server.endpoint),
        ResponseGenerator::new([provider]).unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    ))
    .await
    .unwrap();

    let handle = app
        .presenter()
        .chat
        .reply(CharacterId::Crazy, "act now".into())
        .unwrap();
    let call = server.next().await;
    call.respond
        .send(Reply::Structured(
            r#"{"segments":[{"text":"I will move","commands":["move"]}]}"#,
        ))
        .unwrap();

    assert!(matches!(
        finished(&handle).await.state,
        RequestState::Finished(RequestOutcome::TextGenerationFailed(_))
    ));
    assert_eq!(
        app.character(CharacterId::Crazy)
            .unwrap()
            .state()
            .await
            .unwrap()
            .accepted_replies,
        0
    );
    assert!(
        !app.timeline()
            .iter()
            .any(|event| { matches!(event.content, EventContent::CharacterReply { .. }) })
    );
    app.shutdown().await.unwrap();
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_generation_pinned_to_a_reselected_branch_cannot_commit() {
    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let preset = preset(&server.endpoint);
    let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
    let config = ApplicationConfig::minimal(
        preset,
        ResponseGenerator::new([provider]).unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    );
    let app = ApplicationLifecycle::start(config).await.unwrap();
    let pending = app
        .presenter()
        .chat
        .reply(CharacterId::Crazy, "pinned".into())
        .unwrap();
    let active = server.next().await;
    let selected = app.timeline_selection();
    let changed = app
        .select_timeline_branch(selected.branch_id, selected)
        .unwrap();
    assert!(changed.generation > selected.generation);
    assert!(matches!(
        finished(&pending).await.state,
        RequestState::Cancelled
    ));
    assert_eq!(
        app.character(CharacterId::Crazy)
            .unwrap()
            .state()
            .await
            .unwrap()
            .accepted_replies,
        0
    );
    assert!(
        !app.timeline()
            .iter()
            .any(|event| { matches!(event.content, EventContent::CharacterReply { .. }) })
    );
    let fresh = app
        .presenter()
        .chat
        .reply(CharacterId::Crazy, "new selection".into())
        .unwrap();
    let next = server.next().await;
    drop(active);
    next.respond.send(Reply::Text("current result")).unwrap();
    assert!(matches!(
        finished(&fresh).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    app.shutdown().await.unwrap();
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn queued_reaction_uses_newer_known_player_message_at_dispatch() {
    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let preset = preset(&server.endpoint);
    let provider: Arc<dyn GenerationProvider> =
        Arc::new(CheckedProvider(GeminiProvider::new().unwrap()));
    let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
        preset.clone(),
        ResponseGenerator::new([provider]).unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    ))
    .await
    .unwrap();
    let first = ChatApi::reply(ReplyRequest::new(
        CharacterId::Crazy,
        neuromita::api::ChatApi::publish_message(
            CharacterId::Crazy,
            UserInput::new("first message".into()).unwrap(),
        )
        .unwrap(),
        RequestSource::Presenter,
    ))
    .unwrap();
    let first_call = server.next().await;
    let cause = app
        .character(CharacterId::Crazy)
        .unwrap()
        .observe(UserInput::new("door opened".into()).unwrap())
        .await
        .unwrap();
    let reaction = ChatApi::react(ReactRequest::new(
        CharacterId::Crazy,
        cause,
        Arc::clone(UserInput::new("React to the door".into()).unwrap().text()),
        RequestSource::Presenter,
    ))
    .unwrap();
    let question = ChatApi::reply(ReplyRequest::new(
        CharacterId::Crazy,
        neuromita::api::ChatApi::publish_message(
            CharacterId::Crazy,
            UserInput::new("Why did you open the door?".into()).unwrap(),
        )
        .unwrap(),
        RequestSource::Presenter,
    ))
    .unwrap();
    assert!(app.timeline().iter().any(|event| {
        matches!(&event.content, EventContent::PlayerMessage { text } if text.as_ref() == "Why did you open the door?")
    }));

    first_call
        .respond
        .send(Reply::Text("first answer"))
        .unwrap();
    assert!(matches!(
        finished(&first).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    let reaction_call = server.next().await;
    let user = user_texts(&reaction_call.body);
    assert!(user.contains(&"Why did you open the door?"));
    assert!(user.iter().any(|text| text.contains("React to the door")));
    assert!(
        user.last()
            .is_some_and(|text| text.contains("Событие, вызвавшее текущую реакцию")
                && text.contains("door opened"))
    );
    assert!(
        user.iter()
            .position(|text| text.contains("Why did you open the door?"))
            .is_some_and(|index| index < user.len() - 1)
    );
    assert_eq!(
        user.iter()
            .filter(|text| **text == "Why did you open the door?")
            .count(),
        1
    );
    reaction_call
        .respond
        .send(Reply::Text("because it was closed"))
        .unwrap();
    assert!(matches!(
        finished(&reaction).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    let question_call = server.next().await;
    assert_eq!(
        user_texts(&question_call.body)
            .iter()
            .filter(|text| text.contains("Why did you open the door?"))
            .count(),
        1
    );
    question_call
        .respond
        .send(Reply::Text("the door is open"))
        .unwrap();
    assert!(matches!(
        finished(&question).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    app.shutdown().await.unwrap();
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn queued_input_survives_selection_change_but_stale_generation_does_not_start() {
    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let preset = preset(&server.endpoint);
    let provider: Arc<dyn GenerationProvider> =
        Arc::new(CheckedProvider(GeminiProvider::new().unwrap()));
    let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
        preset.clone(),
        ResponseGenerator::new([provider]).unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    ))
    .await
    .unwrap();
    let first = ChatApi::reply(ReplyRequest::new(
        CharacterId::Crazy,
        neuromita::api::ChatApi::publish_message(
            CharacterId::Crazy,
            UserInput::new("active request".into()).unwrap(),
        )
        .unwrap(),
        RequestSource::Presenter,
    ))
    .unwrap();
    let blocked = server.next().await;
    let waiting = ChatApi::reply(ReplyRequest::new(
        CharacterId::Crazy,
        neuromita::api::ChatApi::publish_message(
            CharacterId::Crazy,
            UserInput::new("queued and already spoken".into()).unwrap(),
        )
        .unwrap(),
        RequestSource::Presenter,
    ))
    .unwrap();
    let selected = app.timeline_selection();
    app.select_timeline_branch(selected.branch_id, selected)
        .unwrap();
    assert!(matches!(
        finished(&first).await.state,
        RequestState::Cancelled
    ));
    assert!(matches!(
        finished(&waiting).await.state,
        RequestState::Cancelled
    ));
    assert!(server.calls.try_recv().is_err());
    let events = app.timeline();
    assert!(events.iter().any(|event| {
        matches!(&event.content, EventContent::PlayerMessage { text } if text.as_ref() == "queued and already spoken")
    }));
    assert!(!events.iter().any(|event| {
        event.request_id == Some(waiting.id())
            && matches!(event.content, EventContent::CharacterReply { .. })
    }));
    drop(blocked);
    app.shutdown().await.unwrap();
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn independent_player_message_is_visible_without_scheduling_generation() {
    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let preset = preset(&server.endpoint);
    let provider: Arc<dyn GenerationProvider> =
        Arc::new(CheckedProvider(GeminiProvider::new().unwrap()));
    let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
        preset.clone(),
        ResponseGenerator::new([provider]).unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    ))
    .await
    .unwrap();

    let input = UserInput::new("Message without an LLM request".into()).unwrap();
    let event_id = input.event_id();
    assert_eq!(
        ChatApi::publish_message(CharacterId::Crazy, input).unwrap(),
        event_id
    );
    ChatApi::publish_message(
        CharacterId::Kind,
        UserInput::new("Only KindMita can hear this".into()).unwrap(),
    )
    .unwrap();
    let world = app.timeline();
    assert_eq!(world.len(), 2);
    assert!(
        world
            .iter()
            .any(|event| event.id == event_id && event.request_id.is_none())
    );

    let reply = ChatApi::reply(ReplyRequest::new(
        CharacterId::Crazy,
        neuromita::api::ChatApi::publish_message(
            CharacterId::Crazy,
            UserInput::new("New question".into()).unwrap(),
        )
        .unwrap(),
        RequestSource::Presenter,
    ))
    .unwrap();
    let call = server.next().await;
    assert_eq!(
        user_texts(&call.body),
        ["Message without an LLM request", "New question"]
    );
    assert!(
        !call
            .body
            .to_string()
            .contains("Only KindMita can hear this")
    );
    call.respond.send(Reply::Text("response")).unwrap();
    assert!(matches!(
        finished(&reply).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    app.shutdown().await.unwrap();
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn character_reset_cancels_only_its_running_generation_and_keeps_input_fact() {
    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let preset = preset(&server.endpoint);
    let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
    let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
        preset.clone(),
        ResponseGenerator::new([provider]).unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    ))
    .await
    .unwrap();

    let mita = ChatApi::reply(ReplyRequest::new(
        CharacterId::Crazy,
        neuromita::api::ChatApi::publish_message(
            CharacterId::Crazy,
            UserInput::new("Question before reset".into()).unwrap(),
        )
        .unwrap(),
        RequestSource::Presenter,
    ))
    .unwrap();
    let mita_call = server.next().await;
    let kind = ChatApi::reply(ReplyRequest::new(
        CharacterId::Kind,
        neuromita::api::ChatApi::publish_message(
            CharacterId::Kind,
            UserInput::new("KindMita stays active".into()).unwrap(),
        )
        .unwrap(),
        RequestSource::Presenter,
    ))
    .unwrap();
    let kind_call = server.next().await;

    let selected = app.timeline_selection();
    let reset_id = neuromita::timeline::EventId::new();
    let api = app.presenter();
    let current = |character| {
        api.conversation
            .current_diagnostic_view(character)
            .map(|view| view.request.id)
    };
    assert_eq!(current(CharacterId::Crazy), Some(mita.id().0));
    assert_eq!(current(CharacterId::Kind), Some(kind.id().0));
    assert_eq!(
        app.reset_character_context(selected, CharacterId::Crazy, reset_id),
        Ok(reset_id)
    );
    assert!(matches!(
        finished(&mita).await.state,
        RequestState::Cancelled
    ));
    assert!(matches!(kind.snapshot().state, RequestState::Processing(_)));
    assert_eq!(current(CharacterId::Crazy), None);
    assert_eq!(current(CharacterId::Kind), Some(kind.id().0));
    assert_eq!(app.at().through, 3);
    assert_eq!(
        app.reset_character_context(selected, CharacterId::Crazy, reset_id),
        Ok(reset_id)
    );
    assert_eq!(app.at().through, 3);

    let mita_view = app
        .character(CharacterId::Crazy)
        .unwrap()
        .get_context(app.at())
        .await
        .unwrap();
    assert!(mita_view.view.messages().is_empty());
    assert_eq!(mita_view.state.accepted_replies, 0);

    kind_call
        .respond
        .send(Reply::Text("KindMita answered"))
        .unwrap();
    assert!(matches!(
        finished(&kind).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    let old = app.timeline();
    assert!(old.iter().any(|event| {
        matches!(&event.content, EventContent::PlayerMessage { text } if text.as_ref() == "Question before reset")
    }));
    assert!(!old.iter().any(|event| {
        event.request_id == Some(mita.id())
            && matches!(event.content, EventContent::CharacterReply { .. })
    }));

    let next = ChatApi::reply(ReplyRequest::new(
        CharacterId::Crazy,
        neuromita::api::ChatApi::publish_message(
            CharacterId::Crazy,
            UserInput::new("After reset".into()).unwrap(),
        )
        .unwrap(),
        RequestSource::Presenter,
    ))
    .unwrap();
    let next_call = server.next().await;
    assert_eq!(user_texts(&next_call.body), ["After reset"]);
    next_call.respond.send(Reply::Text("New answer")).unwrap();
    assert!(matches!(
        finished(&next).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));

    drop(mita_call);
    app.shutdown().await.unwrap();
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stale_reset_is_rejected_without_cancelling_current_request() {
    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let preset = preset(&server.endpoint);
    let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
    let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
        preset.clone(),
        ResponseGenerator::new([provider]).unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    ))
    .await
    .unwrap();
    let selected = app.timeline_selection();
    app.select_timeline_branch(selected.branch_id, selected)
        .unwrap();
    let reply = ChatApi::reply(ReplyRequest::new(
        CharacterId::Crazy,
        neuromita::api::ChatApi::publish_message(
            CharacterId::Crazy,
            UserInput::new("Valid after reselection".into()).unwrap(),
        )
        .unwrap(),
        RequestSource::Presenter,
    ))
    .unwrap();
    let call = server.next().await;
    let at = app.at();
    assert!(
        app.reset_character_context(
            selected,
            CharacterId::Crazy,
            neuromita::timeline::EventId::new()
        )
        .is_err()
    );
    assert_eq!(app.at(), at);
    assert!(matches!(
        reply.snapshot().state,
        RequestState::Processing(_)
    ));
    call.respond.send(Reply::Text("answer")).unwrap();
    assert!(matches!(
        finished(&reply).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    app.shutdown().await.unwrap();
    server.shutdown().await;
}

struct PausedVoice(mpsc::UnboundedSender<oneshot::Sender<()>>);

fn accepted_voice_reply(
    app: &ApplicationLifecycle,
    request: &RequestHandle,
    expected: &str,
) -> neuromita::timeline::EventId {
    let snapshot = request.snapshot();
    let RequestState::Processing(neuromita::request::ProcessingStage::GeneratingVoice {
        event_id,
        text,
    }) = &snapshot.state
    else {
        panic!("expected blocked voice, got {:?}", snapshot.state);
    };
    assert_eq!(text.as_ref(), expected);
    let history = app.timeline();
    let mut replies = history.iter().filter_map(|event| match &event.content {
        EventContent::CharacterReply { text, .. } if event.request_id == Some(request.id()) => {
            Some((event.id, text.as_ref()))
        }
        _ => None,
    });
    let (id, text) = replies.next().unwrap();
    assert_eq!(id, *event_id);
    assert_eq!(text, expected);
    assert!(replies.next().is_none());
    id
}

async fn interrupted_voice(
    request: &RequestHandle,
    reason: CancelReason,
    event_id: neuromita::timeline::EventId,
) -> neuromita::character::AcceptedResponse {
    let snapshot = finished(request).await;
    assert_eq!(snapshot.cancel_reason, Some(reason));
    let RequestState::Finished(RequestOutcome::Success(response)) = &snapshot.state else {
        panic!("unexpected voice result: {:?}", snapshot.state);
    };
    assert_eq!(response.event_id, event_id);
    assert!(response.audio.is_none());
    response.clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_voice_preserves_accepted_history_and_effects_for_the_next_turn() {
    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let (voiced, mut voices) = mpsc::unbounded_channel();
    let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
    let mut config = ApplicationConfig::minimal(
        preset(&server.endpoint),
        ResponseGenerator::new([provider]).unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    );
    config.voice = Arc::new(PausedVoice(voiced));
    let app = ApplicationLifecycle::start(config).await.unwrap();
    neuromita::settings::SettingsApi::edit::<neuromita::settings::SpeechSettings>(|s| {
        s.tts.enabled = true;
    })
    .unwrap();
    app.presenter()
        .settings
        .voice
        .in_launcher
        .set(true)
        .unwrap();
    let request = app
        .presenter()
        .chat
        .reply(CharacterId::Crazy, "first turn".into())
        .unwrap();
    server
        .next()
        .await
        .respond
        .send(Reply::Structured(
            r#"{"segments":[{"text":"accepted reply"}],"attitude_change":2.0,"memory_add":["high|The player likes mint tea"],"working_state":{"focus":"Prepare mint tea"}}"#,
        ))
        .unwrap();
    let release = timeout(Duration::from_secs(5), voices.recv())
        .await
        .unwrap()
        .unwrap();
    let assert_effects = async || {
        let context = app
            .character(CharacterId::Crazy)
            .unwrap()
            .get_context(app.at())
            .await
            .unwrap();
        assert_eq!(context.state.accepted_replies, 1);
        assert_eq!(context.state.attitude, 62.0);
        assert_eq!(context.memories.len(), 1);
        assert_eq!(context.memories[0].content, "The player likes mint tea");
        assert_eq!(context.working_state.focus, "Prepare mint tea");
    };
    let event_id = accepted_voice_reply(&app, &request, "accepted reply");
    assert_effects().await;
    let accepted_at = app.at();
    let conversation = &app.presenter().conversation;
    let before = conversation.snapshot(CharacterId::Crazy).await.unwrap();
    let fence = neuromita::request::TimelineFence {
        at: before.at,
        selection: before.selection,
    };
    let preview = conversation
        .preview_regenerate(CharacterId::Crazy, event_id, fence)
        .await
        .unwrap();
    assert_eq!(preview.accepted_request(), request.id());
    assert_eq!(preview.accepted_message(), event_id);
    let expanded =
        conversation
            .clone()
            .reply_text_when_ready(before.selection, event_id, request.id(), false);
    tokio::pin!(expanded);
    assert!(
        timeout(Duration::from_millis(50), &mut expanded)
            .await
            .is_err()
    );
    assert_eq!(request.cancel(), CancelResult::Requested);
    let response = interrupted_voice(&request, CancelReason::User, event_id).await;
    let raw = timeout(Duration::from_secs(5), expanded)
        .await
        .unwrap()
        .unwrap();
    assert!(raw.contains("attitude_change") && raw.contains("accepted reply"));
    assert_eq!(response.text.as_ref(), "accepted reply");
    assert_eq!(response.effects.len(), 3);
    assert!(release.is_closed());
    assert_eq!(app.at(), accepted_at);
    let after_cancel = conversation
        .preview_regenerate(CharacterId::Crazy, event_id, fence)
        .await
        .unwrap();
    assert_eq!(after_cancel.original_input(), preview.original_input());
    assert_eq!(after_cancel.accepted_request(), request.id());
    assert_effects().await;
    let chat = app.presenter().speech_chat.clone();
    let selection = app.presenter().selection.snapshot();
    let replay = tokio::spawn(async move { chat.replay_voice(selection, fence, event_id).await });
    let mut second_voice = timeout(Duration::from_secs(5), voices.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(app.at(), accepted_at);
    assert_effects().await;
    replay.abort();
    assert!(replay.await.unwrap_err().is_cancelled());
    timeout(Duration::from_secs(5), second_voice.closed())
        .await
        .unwrap();
    assert_eq!(app.at(), accepted_at);
    assert_effects().await;
    app.presenter()
        .settings
        .voice
        .in_launcher
        .set(false)
        .unwrap();
    let next = app
        .presenter()
        .chat
        .reply(CharacterId::Crazy, "next turn".into())
        .unwrap();
    assert!(
        app.presenter()
            .speech_chat
            .replay_voice(selection, fence, event_id)
            .await
            .is_err()
    );
    let call = server.next().await;
    let prompt = call.body.to_string();
    assert!(prompt.contains("The player likes mint tea"));
    assert!(prompt.contains("accepted reply"));
    assert!(prompt.contains("Prepare mint tea"));
    call.respond
        .send(Reply::Text("accepted next turn"))
        .unwrap();
    assert!(matches!(
        finished(&next).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    let after = app
        .character(CharacterId::Crazy)
        .unwrap()
        .get_context(app.at())
        .await
        .unwrap();
    assert_eq!(after.state.accepted_replies, 2);
    assert_eq!(after.state.attitude, 62.0);
    assert_eq!(after.memories.len(), 1);
    assert_eq!(after.memories[0].content, "The player likes mint tea");
    assert_eq!(after.working_state.focus, "Prepare mint tea");
    assert!(matches!(
        conversation
            .preview_regenerate(CharacterId::Crazy, event_id, fence)
            .await,
        Err(neuromita::presentation::ConversationError::StalePreview)
    ));
    app.shutdown().await.unwrap();
    server.shutdown().await;
}

impl neuromita::voice::VoiceProvider for PausedVoice {
    fn synthesize(
        &self,
        _text: Arc<str>,
        _options: neuromita::voice::VoiceOptions,
    ) -> neuromita::voice::VoiceFuture<'_> {
        Box::pin(async {
            let (send, receive) = oneshot::channel();
            self.0.send(send).unwrap();
            let _ = receive.await;
            Ok(neuromita::voice::AudioArtifact {
                format: neuromita::voice::AudioFormat::Wave,
                bytes: Arc::from([0u8; 4]),
            })
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reset_during_voice_preserves_the_reply_in_history_and_resets_context() {
    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let preset = preset(&server.endpoint);
    let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
    let (voice_started, mut voice_calls) = mpsc::unbounded_channel();
    let mut config = ApplicationConfig::minimal(
        preset.clone(),
        ResponseGenerator::new([provider]).unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    );
    config.voice = Arc::new(PausedVoice(voice_started));
    let app = ApplicationLifecycle::start(config).await.unwrap();
    neuromita::settings::SettingsApi::edit::<neuromita::settings::SpeechSettings>(|s| {
        s.tts.enabled = true;
    })
    .unwrap();
    app.presenter()
        .settings
        .voice
        .in_launcher
        .set(true)
        .unwrap();
    app.presenter()
        .settings
        .voice
        .voice
        .set("voice-id".into())
        .unwrap();
    app.presenter()
        .settings
        .voice
        .volume
        .set(neuromita::settings::Volume::new(80).unwrap())
        .unwrap();
    let reply = ChatApi::reply(ReplyRequest::new(
        CharacterId::Crazy,
        neuromita::api::ChatApi::publish_message(
            CharacterId::Crazy,
            UserInput::new("Question requiring voice".into()).unwrap(),
        )
        .unwrap(),
        RequestSource::Presenter,
    ))
    .unwrap();
    let provider_call = server.next().await;
    provider_call
        .respond
        .send(Reply::Text("spoken reply"))
        .unwrap();
    let voice_release = timeout(Duration::from_secs(10), voice_calls.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        app.character(CharacterId::Crazy)
            .unwrap()
            .state()
            .await
            .unwrap()
            .accepted_replies,
        1
    );
    let event_id = accepted_voice_reply(&app, &reply, "spoken reply");
    let reset_id = neuromita::timeline::EventId::new();
    assert_eq!(
        app.reset_character_context(app.timeline_selection(), CharacterId::Crazy, reset_id),
        Ok(reset_id)
    );
    let response = interrupted_voice(&reply, CancelReason::ContextChanged, event_id).await;
    assert_eq!(response.text.as_ref(), "spoken reply");
    assert!(app.timeline().iter().any(|event| event.id == event_id));
    let reset = app
        .character(CharacterId::Crazy)
        .unwrap()
        .get_context(app.at())
        .await
        .unwrap();
    assert!(reset.view.messages().is_empty());
    assert_eq!(reset.state.accepted_replies, 1);
    assert_eq!(
        app.accepted_reply_at(CharacterId::Crazy, reply.id(), app.at())
            .unwrap()
            .unwrap()
            .draft
            .id,
        event_id
    );
    assert!(voice_release.is_closed());
    app.shutdown().await.unwrap();
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shutdown_during_voice_keeps_the_accepted_reply_without_audio() {
    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let preset = preset(&server.endpoint);
    let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
    let (voice_started, mut voice_calls) = mpsc::unbounded_channel();
    let mut config = ApplicationConfig::minimal(
        preset,
        ResponseGenerator::new([provider]).unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    );
    config.voice = Arc::new(PausedVoice(voice_started));
    let app = ApplicationLifecycle::start(config).await.unwrap();
    neuromita::settings::SettingsApi::edit::<neuromita::settings::SpeechSettings>(|s| {
        s.tts.enabled = true;
    })
    .unwrap();
    app.presenter()
        .settings
        .voice
        .in_launcher
        .set(true)
        .unwrap();
    let reply = ChatApi::reply(ReplyRequest::new(
        CharacterId::Crazy,
        ChatApi::publish_message(
            CharacterId::Crazy,
            UserInput::new("Voice must not hold the commit open".into()).unwrap(),
        )
        .unwrap(),
        RequestSource::Presenter,
    ))
    .unwrap();
    server
        .next()
        .await
        .respond
        .send(Reply::Text("accepted text"))
        .unwrap();
    let release = timeout(Duration::from_secs(10), voice_calls.recv())
        .await
        .unwrap()
        .unwrap();
    let event_id = accepted_voice_reply(&app, &reply, "accepted text");
    let stopping = tokio::spawn(async move { app.shutdown().await });
    let response = interrupted_voice(&reply, CancelReason::Shutdown, event_id).await;
    assert_eq!(response.text.as_ref(), "accepted text");
    assert!(release.send(()).is_err());
    timeout(Duration::from_secs(10), stopping)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reset_cancels_queued_reaction_admitted_before_reset() {
    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let preset = preset(&server.endpoint);
    let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
    let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
        preset.clone(),
        ResponseGenerator::new([provider]).unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    ))
    .await
    .unwrap();

    let cause = app
        .character(CharacterId::Crazy)
        .unwrap()
        .observe(UserInput::new("Known door opened".into()).unwrap())
        .await
        .unwrap();
    let first = ChatApi::reply(ReplyRequest::new(
        CharacterId::Crazy,
        neuromita::api::ChatApi::publish_message(
            CharacterId::Crazy,
            UserInput::new("First blocking request".into()).unwrap(),
        )
        .unwrap(),
        RequestSource::Presenter,
    ))
    .unwrap();
    let blocked = server.next().await;
    let reaction = ChatApi::react(ReactRequest::new(
        CharacterId::Crazy,
        cause,
        Arc::clone(UserInput::new("React to door".into()).unwrap().text()),
        RequestSource::Presenter,
    ))
    .unwrap();
    let reset = neuromita::timeline::EventId::new();
    app.reset_character_context(app.timeline_selection(), CharacterId::Crazy, reset)
        .unwrap();
    assert!(matches!(
        finished(&first).await.state,
        RequestState::Cancelled
    ));
    assert!(matches!(
        finished(&reaction).await.state,
        RequestState::Cancelled
    ));
    assert!(server.calls.try_recv().is_err());
    assert_eq!(app.at().through, 3);
    assert_eq!(
        app.character(CharacterId::Crazy)
            .unwrap()
            .state()
            .await
            .unwrap()
            .accepted_replies,
        0
    );
    drop(blocked);
    app.shutdown().await.unwrap();
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn historical_reply_cannot_restore_knowledge_across_a_character_reset() {
    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let preset = preset(&server.endpoint);
    let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
    let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
        preset.clone(),
        ResponseGenerator::new([provider]).unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    ))
    .await
    .unwrap();

    ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("Private knowledge before reset".into()).unwrap(),
    )
    .unwrap();
    let old = app.at();
    app.reset_character_context(
        app.timeline_selection(),
        CharacterId::Crazy,
        neuromita::timeline::EventId::new(),
    )
    .unwrap();

    let stale = ChatApi::reply(
        ReplyRequest::new(
            CharacterId::Crazy,
            neuromita::api::ChatApi::publish_message(
                CharacterId::Crazy,
                UserInput::new("Try old context".into()).unwrap(),
            )
            .unwrap(),
            RequestSource::Presenter,
        )
        .at(neuromita::timeline::ContextPosition::At(old)),
    )
    .unwrap();
    assert!(matches!(
        finished(&stale).await.state,
        RequestState::Cancelled
    ));
    assert!(server.calls.try_recv().is_err());
    assert_eq!(
        app.character(CharacterId::Crazy)
            .unwrap()
            .get_context(old)
            .await
            .unwrap()
            .view
            .messages()[0]
            .content,
        "Private knowledge before reset"
    );

    let independent = ChatApi::reply(ReplyRequest::new(
        CharacterId::Kind,
        neuromita::api::ChatApi::publish_message(
            CharacterId::Kind,
            UserInput::new("Your own earlier view".into()).unwrap(),
        )
        .unwrap(),
        RequestSource::Presenter,
    ))
    .unwrap();
    let call = server.next().await;
    assert_eq!(user_texts(&call.body), ["Your own earlier view"]);
    assert!(
        !call
            .body
            .to_string()
            .contains("Private knowledge before reset")
    );
    call.respond
        .send(Reply::Text("independent answer"))
        .unwrap();
    assert!(matches!(
        finished(&independent).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    app.shutdown().await.unwrap();
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn generated_character_messages_use_shared_conversation_audience() {
    use neuromita::timeline::conversation::{
        ConversationAudience, ConversationMessage, ConversationSpeaker,
    };
    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let preset = preset(&server.endpoint);
    let generator = ResponseGenerator::new([
        Arc::new(GeminiProvider::new().unwrap()) as Arc<dyn GenerationProvider>
    ])
    .unwrap();
    let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
        preset.clone(),
        generator,
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    ))
    .await
    .unwrap();

    let mut audience = ConversationAudience::private_to(CharacterId::Crazy);
    audience.seen_by.insert(CharacterId::Kind);
    audience.targets.extend([
        ConversationSpeaker::Player,
        ConversationSpeaker::Character(CharacterId::Kind),
    ]);
    audience.participants.extend([
        ConversationSpeaker::Player,
        ConversationSpeaker::Character(CharacterId::Crazy),
        ConversationSpeaker::Character(CharacterId::Kind),
    ]);

    let mut shared_input = ConversationAudience::player_to(CharacterId::Crazy);
    shared_input.seen_by.insert(CharacterId::Kind);
    shared_input
        .participants
        .insert(ConversationSpeaker::Character(CharacterId::Kind));

    let mut incoming = ConversationMessage::new(
        "shared-player-input",
        ConversationSpeaker::Player,
        json!("Say hello to Kind Mita"),
        [],
    );
    incoming.audience = shared_input;
    let message_id = incoming.id;
    app.publish_conversation_message(app.timeline_selection(), incoming)
        .unwrap();
    let reply = ChatApi::reply(
        ReplyRequest::new(
            CharacterId::Crazy,
            message_id,
            RequestSource::Client(Uuid::new_v4()),
        )
        .with_audience(audience.clone()),
    )
    .unwrap();
    let call = server.next().await;
    call.respond.send(Reply::Text("Hello, Kind Mita!")).unwrap();
    assert!(matches!(
        finished(&reply).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    let mita = app
        .character(CharacterId::Crazy)
        .unwrap()
        .get_context(app.at())
        .await
        .unwrap();
    let kind = app
        .character(CharacterId::Kind)
        .unwrap()
        .get_context(app.at())
        .await
        .unwrap();
    let source = mita.view.provider_messages();
    let listener = kind.view.provider_messages();
    assert_eq!(source.len(), 2);
    assert_eq!(listener.len(), 2);
    assert_eq!(listener[0]["speaker"], "player");
    assert_eq!(listener[0]["targets"], json!(["Crazy"]));
    assert_eq!(
        listener[0]["timeline_event_id"],
        source[0]["timeline_event_id"]
    );
    assert_eq!(source[1]["role"], "assistant");
    assert_eq!(listener[1]["role"], "user");
    assert_eq!(listener[1]["speaker"], "Crazy");
    assert_eq!(
        source[1]["timeline_event_id"],
        listener[1]["timeline_event_id"]
    );
    assert_eq!(source[1]["targets"], json!(["player", "Kind"]));
    assert_eq!(
        listener[1]["participants"],
        json!(["player", "Crazy", "Kind"])
    );
    assert_eq!(
        listener[1]["content"],
        json!([{"text":"Hello, Kind Mita!"}])
    );

    let mut private = ConversationAudience::private_to(CharacterId::Kind);
    private
        .targets
        .insert(ConversationSpeaker::Character(CharacterId::Crazy));
    private.participants.extend([
        ConversationSpeaker::Character(CharacterId::Kind),
        ConversationSpeaker::Character(CharacterId::Crazy),
    ]);
    let private_reply = ChatApi::reply(
        ReplyRequest::new(
            CharacterId::Kind,
            neuromita::api::ChatApi::publish_message(
                CharacterId::Kind,
                UserInput::new("A private reply".into()).unwrap(),
            )
            .unwrap(),
            RequestSource::Client(Uuid::new_v4()),
        )
        .with_audience(private.clone()),
    )
    .unwrap();
    let call = server.next().await;
    call.respond.send(Reply::Text("Secret response")).unwrap();
    assert!(matches!(
        finished(&private_reply).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    let mita_now = app
        .character(CharacterId::Crazy)
        .unwrap()
        .get_context(app.at())
        .await
        .unwrap();
    let kind_now = app
        .character(CharacterId::Kind)
        .unwrap()
        .get_context(app.at())
        .await
        .unwrap();
    assert_eq!(mita_now.view.count(), 2);
    assert_eq!(kind_now.view.count(), 4);
    assert_eq!(
        kind_now.view.provider_messages()[3]["targets"],
        json!(["Crazy"])
    );
    assert_eq!(kind_now.view.provider_messages()[3]["role"], "assistant");

    let react = ChatApi::react(
        ReactRequest::new(
            CharacterId::Kind,
            neuromita::timeline::EventId(
                Uuid::parse_str(source[1]["timeline_event_id"].as_str().unwrap()).unwrap(),
            ),
            Arc::clone(UserInput::new("React to Mita".into()).unwrap().text()),
            RequestSource::Client(Uuid::new_v4()),
        )
        .with_audience(audience.clone()),
    )
    .unwrap();
    let call = server.next().await;
    call.respond.send(Reply::Text("I heard you!")).unwrap();
    assert!(matches!(
        finished(&react).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    let now_mita = app
        .character(CharacterId::Crazy)
        .unwrap()
        .get_context(app.at())
        .await
        .unwrap();
    let now_kind = app
        .character(CharacterId::Kind)
        .unwrap()
        .get_context(app.at())
        .await
        .unwrap();
    assert_eq!(now_mita.view.count(), 3);
    assert_eq!(now_kind.view.count(), 5);
    assert_eq!(now_mita.view.provider_messages()[2]["speaker"], "Kind");
    assert_eq!(now_kind.view.provider_messages()[4]["role"], "assistant");
    let initiate = ChatApi::initiate(
        neuromita::request::InitiateRequest::new(
            CharacterId::Crazy,
            Arc::clone(
                UserInput::new("Say something to both".into())
                    .unwrap()
                    .text(),
            ),
            RequestSource::Client(Uuid::new_v4()),
        )
        .with_audience(audience),
    )
    .unwrap();
    let call = server.next().await;
    call.respond
        .send(Reply::Text("Everyone can hear me"))
        .unwrap();
    assert!(matches!(
        finished(&initiate).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    let mita_final = app
        .character(CharacterId::Crazy)
        .unwrap()
        .get_context(app.at())
        .await
        .unwrap();
    let kind_final = app
        .character(CharacterId::Kind)
        .unwrap()
        .get_context(app.at())
        .await
        .unwrap();
    assert_eq!(mita_final.view.count(), 4);
    assert_eq!(kind_final.view.count(), 6);
    assert_eq!(mita_final.view.provider_messages()[3]["role"], "assistant");
    assert_eq!(kind_final.view.provider_messages()[5]["role"], "user");

    let missing_speaker = ConversationAudience::private_to(CharacterId::Kind);
    let previous_head = app.at().through;
    let mut message = ConversationMessage::new(
        "player-unseen-by-mita",
        ConversationSpeaker::Player,
        json!("Mita cannot hear this"),
        [],
    );
    message.audience = missing_speaker;
    let message_id = message.id;
    app.publish_conversation_message(app.timeline_selection(), message)
        .unwrap();
    assert!(matches!(
        ChatApi::reply(ReplyRequest::new(
            CharacterId::Crazy,
            message_id,
            RequestSource::Client(Uuid::new_v4())
        )),
        Err(SubmitError::InvalidTargetEvent)
    ));
    assert_eq!(app.at().through, previous_head + 1);

    app.shutdown().await.unwrap();
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn secret_reveal_is_character_scoped_and_committed_only_with_a_valid_reply() {
    use neuromita::prompts::PromptCatalog;
    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let config = ApplicationConfig::minimal(
        preset(&server.endpoint),
        ResponseGenerator::new([
            Arc::new(GeminiProvider::new().unwrap()) as Arc<dyn GenerationProvider>
        ])
        .unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    )
    .with_prompt_catalog(PromptCatalog::new(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Prompts"),
    ));
    let app = ApplicationLifecycle::start(config).await.unwrap();
    let no = r#"{"segments":[{"text":"Wait."}],"secret_exposed":false}"#;
    let yes = r#"{"segments":[{"text":"Now you know."}],"secret_exposed":true}"#;
    let invalid = r#"{"segments":[{"text":"Wrong","commands":["move"]}],"secret_exposed":true}"#;
    for (actor, answer, pending, accepted, revealed) in [
        (CharacterId::Crazy, no, true, true, false),
        (CharacterId::Crazy, invalid, true, false, false),
        (CharacterId::Crazy, yes, true, true, true),
        (CharacterId::Crazy, yes, false, true, true),
        (CharacterId::Crazy, no, false, true, true),
        (CharacterId::Kind, yes, false, false, false),
        (CharacterId::Ghost, yes, true, true, true),
        (CharacterId::Creepy, yes, true, true, true),
    ] {
        let handle = app
            .presenter()
            .conversation
            .reply(actor, "Hello".into())
            .unwrap();
        let incoming = server.next().await;
        let system = &incoming.body["systemInstruction"]["parts"];
        let schema = system
            .as_array()
            .unwrap()
            .iter()
            .find_map(|part| {
                let raw = part["text"]
                    .as_str()?
                    .strip_prefix("Return only JSON conforming to this response schema:\n")?;
                Some(serde_json::from_str::<Value>(raw).unwrap())
            })
            .unwrap_or_else(|| incoming.body["generationConfig"]["responseSchema"].clone());
        assert!(schema["properties"]["segments"].is_object());
        assert_eq!(
            schema["properties"]["secret_exposed"].is_object(),
            pending,
            "{actor}"
        );
        assert_eq!(
            schema["required"]
                .as_array()
                .unwrap()
                .iter()
                .any(|k| k == "secret_exposed"),
            pending
        );
        if actor == CharacterId::Crazy {
            let text = system.to_string();
            assert_eq!(
                text.contains("теперь ты раскрываешь свою истинную сущность"),
                !pending
            );
            assert_eq!(
                text.contains("Следующие фразы — твой первый шаг"),
                !pending && answer == yes
            );
        }
        incoming.respond.send(Reply::Structured(answer)).unwrap();
        let state = &finished(&handle).await.state;
        assert_eq!(
            matches!(state, RequestState::Finished(RequestOutcome::Success(_))),
            accepted,
            "{actor} {state:?}"
        );
        let variables = app
            .character(actor)
            .unwrap()
            .debug_variables()
            .await
            .unwrap();
        assert_eq!(
            variables
                .get("secretExposed")
                .and_then(Value::as_bool)
                .unwrap_or_default(),
            revealed,
            "{actor}"
        );
    }
    app.shutdown().await.unwrap();
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn prompt_nonlocal_set_is_persisted_only_after_accepted_reply() {
    use neuromita::prompts::PromptCatalog;
    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let root = std::env::temp_dir().join(format!("neuromita-dsl-set-{}", Uuid::new_v4()));
    let set = root.join("Crazy/Default");
    std::fs::create_dir_all(set.join("Main")).unwrap();
    std::fs::write(set.join("config.json"), r#"{"variables":{"Love":10}}"#).unwrap();
    std::fs::write(set.join("main_template.txt"), "[<@Main/state.script>]").unwrap();
    std::fs::write(
        set.join("Main/state.script"),
        "SET Love = Love + 2\nRETURN str(Love)\n",
    )
    .unwrap();
    let config = ApplicationConfig::minimal(
        preset(&server.endpoint),
        ResponseGenerator::new([
            Arc::new(GeminiProvider::new().unwrap()) as Arc<dyn GenerationProvider>
        ])
        .unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    )
    .with_prompt_catalog(PromptCatalog::new(&root));
    let app = ApplicationLifecycle::start(config).await.unwrap();

    let first = app
        .presenter()
        .conversation
        .reply(CharacterId::Crazy, "first".into())
        .unwrap();
    let incoming = server.next().await;
    assert!(incoming.body.to_string().contains("12"));
    let before = app
        .character(CharacterId::Crazy)
        .unwrap()
        .debug_variables()
        .await
        .unwrap();
    assert!(!before.contains_key("Love"));
    incoming
        .respond
        .send(Reply::Text("first accepted"))
        .unwrap();
    assert!(matches!(
        finished(&first).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    let accepted = app
        .character(CharacterId::Crazy)
        .unwrap()
        .debug_variables()
        .await
        .unwrap();
    assert_eq!(accepted.get("Love"), Some(&serde_json::json!(12)));

    let failed = app
        .presenter()
        .conversation
        .reply(CharacterId::Crazy, "second".into())
        .unwrap();
    let incoming = server.next().await;
    assert!(incoming.body.to_string().contains("14"));
    incoming.respond.send(Reply::Status(400)).unwrap();
    assert!(matches!(
        finished(&failed).await.state,
        RequestState::Finished(RequestOutcome::TextGenerationFailed(_))
    ));
    let after_failed = app
        .character(CharacterId::Crazy)
        .unwrap()
        .debug_variables()
        .await
        .unwrap();
    assert_eq!(after_failed.get("Love"), Some(&serde_json::json!(12)));

    let third = app
        .presenter()
        .conversation
        .reply(CharacterId::Crazy, "third".into())
        .unwrap();
    let incoming = server.next().await;
    assert!(incoming.body.to_string().contains("14"));
    incoming
        .respond
        .send(Reply::Text("third accepted"))
        .unwrap();
    assert!(matches!(
        finished(&third).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    let after_third = app
        .character(CharacterId::Crazy)
        .unwrap()
        .debug_variables()
        .await
        .unwrap();
    assert_eq!(after_third.get("Love"), Some(&serde_json::json!(14)));
    app.shutdown().await.unwrap();
    server.shutdown().await;
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn selected_prompt_post_dsl_persists_only_accepted_changes() {
    use neuromita::prompts::PromptCatalog;
    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let root = std::env::temp_dir().join(format!("neuromita-postdsl-{}", Uuid::new_v4()));
    let set = root.join("Crazy/Default");
    std::fs::create_dir_all(set.join("PostScripts")).unwrap();
    std::fs::create_dir_all(set.join("Main")).unwrap();
    std::fs::write(set.join("main_template.txt"), "[<Main/identity.txt>]").unwrap();
    std::fs::write(set.join("Main/identity.txt"), "Love is [{Love}]").unwrap();
    std::fs::write(set.join("config.json"), r#"{"custom_params":[{"name":"Love","change_command":"love_change","initial":10,"op":"add","type":"int"}]}"#).unwrap();
    std::fs::write(
        set.join("PostScripts/main_rules.postscript"),
        "RULE strip\n MATCH REGEX \"\\*\\*\"\n ACTIONS\n REMOVE_MATCH\n END_ACTIONS\nEND_RULE\n",
    )
    .unwrap();
    let config = ApplicationConfig::minimal(
        preset(&server.endpoint),
        ResponseGenerator::new([
            Arc::new(GeminiProvider::new().unwrap()) as Arc<dyn GenerationProvider>
        ])
        .unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    )
    .with_prompt_catalog(PromptCatalog::new(&root));
    let app = ApplicationLifecycle::start(config).await.unwrap();

    let accepted = app
        .presenter()
        .conversation
        .reply(CharacterId::Crazy, "first".into())
        .unwrap();
    let call = server.next().await;
    assert!(call.body.to_string().contains("Love is 10"));
    call.respond
        .send(Reply::Structured(
            r#"{"segments":[{"text":"**hello**"}],"custom_fields":{"love_change":5}}"#,
        ))
        .unwrap();
    assert!(matches!(
        finished(&accepted).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    let snapshot = app
        .character(CharacterId::Crazy)
        .unwrap()
        .get_context(app.at())
        .await
        .unwrap();
    assert!(
        snapshot
            .view
            .messages()
            .iter()
            .any(|message| message.content == "hello")
    );

    let rejected = app
        .presenter()
        .conversation
        .reply(CharacterId::Crazy, "second".into())
        .unwrap();
    let call = server.next().await;
    assert!(call.body.to_string().contains("Love is 15"));
    call.respond
        .send(Reply::Structured(
            r#"{"segments":[{"text":"bad"}],"custom_fields":{"unknown_field":999}}"#,
        ))
        .unwrap();
    assert!(matches!(
        finished(&rejected).await.state,
        RequestState::Finished(RequestOutcome::TextGenerationFailed(_))
    ));
    let third = app
        .presenter()
        .conversation
        .reply(CharacterId::Crazy, "third".into())
        .unwrap();
    let call = server.next().await;
    assert!(call.body.to_string().contains("Love is 15"));
    call.respond.send(Reply::Text("third accepted")).unwrap();
    assert!(matches!(
        finished(&third).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    app.shutdown().await.unwrap();
    server.shutdown().await;
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn queued_prompt_snapshot_survives_hot_reload_and_freezes_post_dsl() {
    use neuromita::prompts::PromptCatalog;
    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let root = std::env::temp_dir().join(format!("neuromita-snapshot-{}", Uuid::new_v4()));
    let set = root.join("Crazy/Default");
    std::fs::create_dir_all(set.join("PostScripts")).unwrap();
    std::fs::create_dir_all(set.join("Main")).unwrap();
    std::fs::write(
        set.join("config.json"),
        r#"{"variables":{"player_name":"Old"}}"#,
    )
    .unwrap();
    std::fs::write(set.join("main_template.txt"), "[<Main/identity.txt>]").unwrap();
    std::fs::write(set.join("Main/identity.txt"), "Name [{player_name}]").unwrap();
    std::fs::write(set.join("PostScripts/main_rules.postscript"),
        "RULE rewrite\n MATCH TEXT \"hello\"\n ACTIONS\n REPLACE_MATCH WITH \"cached\"\n END_ACTIONS\nEND_RULE").unwrap();
    let alternate = root.join("Crazy/Alternative");
    std::fs::create_dir_all(alternate.join("PostScripts")).unwrap();
    std::fs::write(
        alternate.join("config.json"),
        r#"{"variables":{"player_name":"New"}}"#,
    )
    .unwrap();
    std::fs::write(alternate.join("main_template.txt"), "[<identity.txt>]").unwrap();
    std::fs::write(alternate.join("identity.txt"), "Alternate [{player_name}]").unwrap();
    std::fs::write(alternate.join("PostScripts/main_rules.postscript"),
        "RULE rewrite\n MATCH TEXT \"hello\"\n ACTIONS\n REPLACE_MATCH WITH \"fresh\"\n END_ACTIONS\nEND_RULE").unwrap();
    let app = ApplicationLifecycle::start(
        ApplicationConfig::minimal(
            preset(&server.endpoint),
            ResponseGenerator::new([
                Arc::new(GeminiProvider::new().unwrap()) as Arc<dyn GenerationProvider>
            ])
            .unwrap(),
            limits(),
            "127.0.0.1:0".parse().unwrap(),
        )
        .with_prompt_catalog(PromptCatalog::new(&root)),
    )
    .await
    .unwrap();
    let first = app
        .presenter()
        .conversation
        .reply(CharacterId::Crazy, "first".into())
        .unwrap();
    let first_call = server.next().await;
    assert!(first_call.body.to_string().contains("Name Old"));
    let queued = app
        .presenter()
        .conversation
        .reply(CharacterId::Crazy, "queued".into())
        .unwrap();
    std::fs::write(
        set.join("config.json"),
        r#"{"variables":{"player_name":"New"}}"#,
    )
    .unwrap();
    std::fs::write(set.join("Main/identity.txt"), "Changed [{player_name}]").unwrap();
    std::fs::write(set.join("PostScripts/main_rules.postscript"),
        "RULE rewrite\n MATCH TEXT \"hello\"\n ACTIONS\n REPLACE_MATCH WITH \"fresh\"\n END_ACTIONS\nEND_RULE").unwrap();
    app.presenter()
        .settings
        .characters
        .for_character(CharacterId::Crazy)
        .prompt_set
        .set(Some("Alternative".into()))
        .unwrap();
    first_call.respond.send(Reply::Text("hello")).unwrap();
    assert!(matches!(
        finished(&first).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    let queued_call = server.next().await;
    assert!(
        queued_call.body.to_string().contains("Name Old"),
        "queued prompt must retain old resources"
    );
    assert!(!queued_call.body.to_string().contains("Changed New"));
    queued_call.respond.send(Reply::Text("hello")).unwrap();
    assert!(matches!(
        finished(&queued).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    let next = app
        .presenter()
        .conversation
        .reply(CharacterId::Crazy, "new".into())
        .unwrap();
    let new_call = server.next().await;
    assert!(new_call.body.to_string().contains("Alternate New"));
    new_call.respond.send(Reply::Text("hello")).unwrap();
    assert!(matches!(
        finished(&next).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    app.presenter()
        .settings
        .characters
        .for_character(CharacterId::Crazy)
        .prompt_set
        .set(Some("Default".into()))
        .unwrap();
    let changed = app
        .presenter()
        .conversation
        .reply(CharacterId::Crazy, "changed".into())
        .unwrap();
    let changed_call = server.next().await;
    assert!(changed_call.body.to_string().contains("Changed New"));
    changed_call.respond.send(Reply::Text("hello")).unwrap();
    assert!(matches!(
        finished(&changed).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));

    std::fs::write(
        set.join("PostScripts/main_rules.postscript"),
        "unexpected invalid rule",
    )
    .unwrap();
    assert!(matches!(
        app.presenter()
            .conversation
            .reply(CharacterId::Crazy, "invalid".into()),
        Err(neuromita::presentation::PresenterError::Submit(
            SubmitError::PromptUnavailable(_)
        ))
    ));
    assert!(server.calls.try_recv().is_err());

    let history = app
        .character(CharacterId::Crazy)
        .unwrap()
        .get_context(app.at())
        .await
        .unwrap();
    let contents: Vec<_> = history
        .view
        .messages()
        .iter()
        .map(|message| message.content.clone())
        .collect();
    assert!(contents.iter().filter(|m| m.as_str() == "cached").count() >= 2);
    assert!(contents.iter().any(|m| m.as_str() == "fresh"));
    app.shutdown().await.unwrap();
    server.shutdown().await;
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn preset_is_frozen_at_admission_and_missing_preset_is_rejected_before_queue() {
    use std::collections::BTreeMap;

    use neuromita::{
        generation::PresetCatalog,
        settings::{PresetId, PresetSelection, SettingsApi},
    };

    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let named = |name: &str| {
        GenerationPreset::new(ProviderTemplate::Gemini(
            GeminiTemplate::new(
                &server.endpoint,
                name,
                "test-key",
                GenerationSettings::new(0.7, 512, Duration::from_secs(10)).unwrap(),
            )
            .unwrap(),
        ))
    };
    let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
    let mut config = ApplicationConfig::minimal(
        named("alpha"),
        ResponseGenerator::new([provider]).unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    );
    config.presets = PresetCatalog::new(BTreeMap::from([
        (PresetId(0), named("alpha")),
        (PresetId(1), named("beta")),
    ]));
    let app = ApplicationLifecycle::start(config).await.unwrap();
    let first = app
        .presenter()
        .chat
        .reply(CharacterId::Crazy, "one".into())
        .unwrap();
    let first_call = server.next().await;
    assert!(first_call.path.contains("models/alpha:generateContent"));
    let waiting = app
        .presenter()
        .chat
        .reply(CharacterId::Crazy, "two".into())
        .unwrap();

    neuromita::api::PresetApi::select_active(None, Some(PresetId(1))).unwrap();
    app.presenter()
        .settings
        .characters
        .for_character(CharacterId::Crazy)
        .react
        .set(PresetSelection::Specific(PresetId(0)))
        .unwrap();

    first_call.respond.send(Reply::Text("first reply")).unwrap();
    assert!(matches!(
        finished(&first).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    let second_call = server.next().await;
    assert!(second_call.path.contains("models/alpha:generateContent"));
    second_call
        .respond
        .send(Reply::Text("second reply"))
        .unwrap();
    assert!(matches!(
        finished(&waiting).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));

    let event = ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("react to this".into()).unwrap(),
    )
    .unwrap();
    let reaction = ChatApi::react(ReactRequest::new(
        CharacterId::Crazy,
        event,
        "react",
        RequestSource::Presenter,
    ))
    .unwrap();
    let reaction_call = server.next().await;
    assert!(reaction_call.path.contains("models/alpha:generateContent"));
    reaction_call.respond.send(Reply::Text("reaction")).unwrap();
    assert!(matches!(
        finished(&reaction).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));

    let before = SettingsApi::snapshot_all().unwrap();
    assert!(
        app.presenter()
            .settings
            .characters
            .for_character(CharacterId::Crazy)
            .reply
            .set(PresetSelection::Specific(PresetId(999)))
            .is_err()
    );
    assert_eq!(
        SettingsApi::snapshot_all().unwrap().revision,
        before.revision
    );
    assert!(server.calls.try_recv().is_err());

    app.shutdown().await.unwrap();
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn profile_change_during_generation_preserves_request_character_and_next_preset() {
    use neuromita::{
        generation::PresetCatalog,
        settings::{PresetId, PresetSelection},
    };
    use std::collections::BTreeMap;

    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let named = |model: &str| {
        GenerationPreset::new(ProviderTemplate::Gemini(
            GeminiTemplate::new(
                &server.endpoint,
                model,
                "test-key",
                GenerationSettings::new(0.7, 512, Duration::from_secs(10)).unwrap(),
            )
            .unwrap(),
        ))
    };
    let mut config = ApplicationConfig::minimal(
        named("alpha"),
        ResponseGenerator::new([
            Arc::new(GeminiProvider::new().unwrap()) as Arc<dyn GenerationProvider>
        ])
        .unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    );
    config.presets = PresetCatalog::new(BTreeMap::from([
        (PresetId(0), named("alpha")),
        (PresetId(1), named("beta")),
    ]));
    let app = ApplicationLifecycle::start(config).await.unwrap();

    // The original request has already entered generation with Crazy and alpha.
    let original = app
        .presenter()
        .chat
        .reply(CharacterId::Crazy, "crazy before edit".into())
        .unwrap();
    let blocked = server.next().await;
    assert!(blocked.path.contains("models/alpha:generateContent"));

    // The settings editor now changes only Crazy. It cannot re-target the
    // accepted in-flight request, and Kind retains her own default settings.
    let before = app
        .presenter()
        .settings
        .characters
        .profile(CharacterId::Crazy)
        .unwrap();
    let mut changed = before.settings().clone();
    changed.presets.reply = PresetSelection::Specific(PresetId(1));
    app.presenter()
        .settings
        .characters
        .save_profile(&before, changed)
        .unwrap();
    assert_eq!(
        app.presenter()
            .settings
            .characters
            .profile(CharacterId::Kind)
            .unwrap()
            .settings()
            .presets
            .reply,
        PresetSelection::Active
    );

    // As if the user selected Kind in chat while Crazy's provider is still
    // busy: completing Crazy's late response must not contaminate Kind.
    let kind = app
        .presenter()
        .chat
        .reply(CharacterId::Kind, "kind after switch".into())
        .unwrap();
    blocked.respond.send(Reply::Text("Crazy original")).unwrap();
    assert!(matches!(
        finished(&original).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    let kind_call = server.next().await;
    assert!(kind_call.path.contains("models/alpha:generateContent"));
    kind_call.respond.send(Reply::Text("Kind reply")).unwrap();
    assert!(matches!(
        finished(&kind).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    assert_eq!(
        app.character(CharacterId::Crazy)
            .unwrap()
            .state()
            .await
            .unwrap()
            .accepted_replies,
        1
    );
    assert_eq!(
        app.character(CharacterId::Kind)
            .unwrap()
            .state()
            .await
            .unwrap()
            .accepted_replies,
        1
    );

    // Re-select Crazy: the *next* request gets beta, not the old in-flight one.
    let resumed = app
        .presenter()
        .chat
        .reply(CharacterId::Crazy, "crazy after edit".into())
        .unwrap();
    let newer = server.next().await;
    assert!(newer.path.contains("models/beta:generateContent"));
    newer.respond.send(Reply::Text("Crazy new")).unwrap();
    assert!(matches!(
        finished(&resumed).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    assert_eq!(
        app.character(CharacterId::Crazy)
            .unwrap()
            .state()
            .await
            .unwrap()
            .accepted_replies,
        2
    );
    assert_eq!(
        app.character(CharacterId::Kind)
            .unwrap()
            .state()
            .await
            .unwrap()
            .accepted_replies,
        1
    );
    for request in [original.id(), kind.id(), resumed.id()] {
        assert!(app.timeline().iter().any(|event| {
            event.request_id == Some(request)
                && matches!(event.content, EventContent::CharacterReply { .. })
        }));
    }

    // Even after changing Crazy's profile, cancelling a pending Kind request
    // must discard its late completion without affecting either character.
    let cancelled = app
        .presenter()
        .chat
        .reply(CharacterId::Kind, "cancel before completion".into())
        .unwrap();
    let late = server.next().await;
    assert!(late.path.contains("models/alpha:generateContent"));
    assert!(matches!(
        app.presenter().chat.cancel(cancelled.id()).unwrap(),
        CancelResult::Cancelled | CancelResult::Requested
    ));
    assert!(matches!(
        finished(&cancelled).await.state,
        RequestState::Cancelled
    ));
    let _ = late.respond.send(Reply::Text("late and ignored"));
    assert!(!app.timeline().iter().any(|event| {
        event.request_id == Some(cancelled.id())
            && matches!(event.content, EventContent::CharacterReply { .. })
    }));
    assert_eq!(
        app.character(CharacterId::Kind)
            .unwrap()
            .state()
            .await
            .unwrap()
            .accepted_replies,
        1
    );
    assert_eq!(
        app.character(CharacterId::Crazy)
            .unwrap()
            .state()
            .await
            .unwrap()
            .accepted_replies,
        2
    );

    app.shutdown().await.unwrap();
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn preset_api_exposes_separate_catalog_crud_without_touching_settings() {
    use neuromita::{
        api::PresetApi,
        generation::{GeminiPresetDefinition, PresetCatalogError, PresetDefinition, PresetRecord},
        settings::SettingsApi,
    };

    let _serial = CORE_TEST_MUTEX.lock().await;
    assert!(matches!(
        PresetApi::list(),
        Err(PresetCatalogError::Unavailable)
    ));
    let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
    let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
        preset("http://localhost:8800/v1beta/"),
        ResponseGenerator::new([provider]).unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    ))
    .await
    .unwrap();

    let settings_before = SettingsApi::snapshot_all().unwrap();
    let make = |model: &str| PresetRecord {
        manual: false,
        resilience: Default::default(),
        name: model.into(),
        definition: PresetDefinition::Gemini(GeminiPresetDefinition {
            options: Default::default(),
            transforms: Vec::new(),
            endpoint: "http://127.0.0.1:8800/v1beta/".into(),
            model: model.into(),
            credential: "EXAMPLE_GEMINI_KEY".into(),
            temperature: 0.7,
            max_output_tokens: 128,
            timeout_ms: 2000,
        }),
    };
    let id = PresetApi::create(make("first")).unwrap();
    assert_eq!(PresetApi::list().unwrap().len(), 1);
    PresetApi::update(id, make("second")).unwrap();
    assert_eq!(PresetApi::list().unwrap()[0].1.name, "second");
    assert_eq!(
        SettingsApi::snapshot_all().unwrap().revision,
        settings_before.revision
    );
    PresetApi::delete(id).unwrap();
    assert!(PresetApi::list().unwrap().is_empty());
    app.shutdown().await.unwrap();
    assert!(matches!(
        PresetApi::list(),
        Err(PresetCatalogError::Unavailable)
    ));
}

#[cfg(feature = "sqlite-system")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cleared_chat_cannot_reopen_diagnostics_through_the_last_request() {
    use neuromita::{
        presentation::ConversationChange,
        settings::{RequestArchiveSettings, SettingsApi},
    };
    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let root = std::env::temp_dir().join(format!("nm-cleared-chat-{}", Uuid::new_v4()));
    let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
    let config = ApplicationConfig::persistent(
        preset(&server.endpoint),
        ResponseGenerator::new([provider]).unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
        &root,
    )
    .unwrap();
    let app = ApplicationLifecycle::start(config).await.unwrap();
    SettingsApi::edit::<RequestArchiveSettings>(|settings| settings.enabled = true).unwrap();
    let actor = CharacterId::Crazy;
    let conversation = &app.presenter().conversation;
    let handle = conversation.reply(actor, "Hidden question".into()).unwrap();
    server
        .next()
        .await
        .respond
        .send(Reply::Text("Hidden answer"))
        .unwrap();
    assert!(matches!(
        finished(&handle).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    let snapshot = conversation.snapshot(actor).await.unwrap();
    let event = snapshot
        .messages
        .iter()
        .find(|m| m.diagnostic_request() == Some(handle.id()))
        .unwrap()
        .event_id;
    let archived =
        || conversation.archived_reply_text(snapshot.selection, event, handle.id(), false);
    assert_eq!(
        conversation
            .current_diagnostic_view(actor)
            .unwrap()
            .request
            .id,
        handle.id().0
    );
    assert!(archived().is_some());
    let preview = conversation
        .preview_change(actor, ConversationChange::ClearMessages)
        .await
        .unwrap();
    conversation.apply_change(preview).unwrap();
    assert!(archived().is_none());
    assert!(conversation.current_diagnostic_view(actor).is_none());
    app.shutdown().await.unwrap();
    server.shutdown().await;
    assert!(
        root.join("RequestContexts")
            .join(format!("{}.json", handle.id().0))
            .is_file()
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[cfg(feature = "sqlite-system")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn persistent_bootstrap_and_preset_presenter_survive_restart() {
    use neuromita::{
        generation::{GeminiPresetDefinition, PresetDefinition, PresetRecord},
        settings::{PresetSelection, SettingsApi},
    };

    let _serial = CORE_TEST_MUTEX.lock().await;
    let mut server = GeminiServer::start().await;
    let directory = std::env::temp_dir().join(format!("neuromita-catalog-{}", Uuid::new_v4()));
    let record = |model: &str| PresetRecord {
        manual: false,
        resilience: Default::default(),
        name: model.to_owned(),
        definition: PresetDefinition::Gemini(GeminiPresetDefinition {
            options: Default::default(),
            transforms: Vec::new(),
            endpoint: "http://127.0.0.1:8100/v1beta/".to_owned(),
            model: model.to_owned(),
            credential: "EXAMPLE_GEMINI_KEY".into(),
            temperature: 0.7,
            max_output_tokens: 256,
            timeout_ms: 5000,
        }),
    };
    let endpoint = server.endpoint.clone();
    let setup = || {
        let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
        ApplicationConfig::persistent(
            preset(&endpoint),
            ResponseGenerator::new([provider]).unwrap(),
            limits(),
            "127.0.0.1:0".parse().unwrap(),
            &directory,
        )
        .unwrap()
    };

    let app = ApplicationLifecycle::start(setup()).await.unwrap();
    let original_branch = app.at().branch_id;
    neuromita::settings::SettingsApi::edit::<neuromita::settings::RequestArchiveSettings>(
        |settings| settings.enabled = true,
    )
    .unwrap();
    let request = app
        .presenter()
        .chat
        .reply(CharacterId::Crazy, "Remember tea".into())
        .unwrap();
    server.next().await.respond.send(Reply::Structured(r#"{"segments":[{"text":"Remembered tea"}],"attitude_change":1.0,"memory_add":["high|Player likes green tea"]}"#)).unwrap();
    assert!(matches!(
        finished(&request).await.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    let presets = &app.presenter().presets;
    let mut changes = presets.observe();
    assert_eq!(changes.borrow_and_update().revision, 0);
    let initial_settings_revision = SettingsApi::snapshot_all().unwrap().revision;
    let id = presets.create(record("first-model")).unwrap();
    changes.changed().await.unwrap();
    assert_eq!(changes.borrow_and_update().entries[&id].name, "first-model");
    assert_eq!(
        SettingsApi::snapshot_all().unwrap().revision,
        initial_settings_revision
    );
    presets.update(id, record("second-model")).unwrap();
    changes.changed().await.unwrap();
    assert_eq!(
        changes.borrow_and_update().entries[&id].name,
        "second-model"
    );
    app.presenter()
        .settings
        .characters
        .for_character(CharacterId::Crazy)
        .reply
        .set(PresetSelection::Specific(id))
        .unwrap();
    app.presenter()
        .settings
        .presets
        .active
        .set(Some(id))
        .unwrap();
    app.shutdown().await.unwrap();

    assert!(directory.join("settings.json").exists());
    let stored = std::fs::read_to_string(directory.join("presets.json")).unwrap();
    assert!(stored.contains("second-model"));
    assert!(stored.contains("EXAMPLE_GEMINI_KEY"));
    assert!(!stored.contains("test-key"));

    let app = ApplicationLifecycle::start(setup()).await.unwrap();
    assert_eq!(app.at().branch_id, original_branch);
    let sandbox = app
        .presenter()
        .personal_sandbox
        .snapshot(neuromita::presentation::ChatRoster::single(
            CharacterId::Crazy,
        ))
        .await
        .unwrap();
    assert!(sandbox.latest_usage.is_some());
    let restored = app
        .character(CharacterId::Crazy)
        .unwrap()
        .get_context(app.at())
        .await
        .unwrap();
    assert_eq!(restored.state.accepted_replies, 1);
    assert_eq!(restored.state.attitude, 61.0);
    assert_eq!(restored.memories.len(), 1);
    assert_eq!(restored.memories[0].content, "Player likes green tea");
    assert_eq!(app.presenter().presets.list()[0].0, id);
    assert_eq!(app.presenter().presets.list()[0].1.name, "second-model");
    assert_eq!(app.presenter().settings.presets.active.get(), Some(id));
    assert_eq!(
        app.presenter()
            .settings
            .characters
            .for_character(CharacterId::Crazy)
            .reply
            .get(),
        PresetSelection::Specific(id)
    );
    assert!(app.presenter().presets.delete(id).is_err());
    assert!(neuromita::api::PresetApi::delete(id).is_err());
    app.shutdown().await.unwrap();
    let app = ApplicationLifecycle::start(setup()).await.unwrap();
    app.presenter().presets.require_configured(id).unwrap();
    assert_eq!(app.presenter().settings.presets.active.get(), Some(id));
    app.shutdown().await.unwrap();
    server.shutdown().await;
    std::fs::remove_dir_all(&directory).unwrap();
}

#[cfg(feature = "sqlite-system")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unconfigured_core_administers_settings_and_reloads_without_fallback() {
    use neuromita::{
        generation::{
            GeminiPresetDefinition, PresetCatalogError, PresetDefinition, PresetId, PresetRecord,
        },
        settings::{PresetSelection, Volume},
    };
    let _serial = CORE_TEST_MUTEX.lock().await;
    let directory = std::env::temp_dir().join(format!("neuromita-unconfigured-{}", Uuid::new_v4()));
    let setup = || {
        ApplicationConfig::persistent_unconfigured(
            ResponseGenerator::new([
                Arc::new(GeminiProvider::new().unwrap()) as Arc<dyn GenerationProvider>
            ])
            .unwrap(),
            limits(),
            "127.0.0.1:0".parse().unwrap(),
            &directory,
        )
        .unwrap()
    };
    let app = ApplicationLifecycle::start(setup()).await.unwrap();
    let view = app
        .presenter()
        .conversation
        .snapshot(CharacterId::Crazy)
        .await
        .unwrap();
    assert!(view.messages.is_empty());
    assert!(matches!(view.model, Err(PresetCatalogError::NoSelection)));
    assert!(app.presenter().presets.require(PresetId(0)).is_err());
    let id = app
        .presenter()
        .presets
        .create(PresetRecord {
            manual: false,
            resilience: Default::default(),
            name: "Explicit".into(),
            definition: PresetDefinition::Gemini(GeminiPresetDefinition {
                options: Default::default(),
                transforms: Vec::new(),
                endpoint: "http://127.0.0.1:1/v1beta/".into(),
                model: "explicit-model".into(),
                credential: "NEUROMITA_MISSING_FIXTURE_CREDENTIAL_42".into(),
                temperature: 0.7,
                max_output_tokens: 100,
                timeout_ms: 1000,
            }),
        })
        .unwrap();
    app.presenter().presets.require(id).unwrap();
    app.presenter()
        .settings
        .presets
        .active
        .set(Some(id))
        .unwrap();
    app.presenter()
        .settings
        .characters
        .for_character(CharacterId::Kind)
        .reply
        .set(PresetSelection::Specific(id))
        .unwrap();
    app.presenter()
        .settings
        .voice
        .volume
        .set(Volume::new(37).unwrap())
        .unwrap();
    let view = app
        .presenter()
        .conversation
        .snapshot(CharacterId::Crazy)
        .await
        .unwrap();
    assert!(matches!(
        view.model,
        Err(PresetCatalogError::MissingCredential(_))
    ));
    let mut connections = app.presenter().connections.observe();
    connections.borrow_and_update();
    let client = TcpStream::connect(app.server().address()).await.unwrap();
    timeout(Duration::from_secs(2), connections.changed())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(connections.borrow_and_update().connected_clients, 1);
    drop(client);
    app.shutdown().await.unwrap();
    let app = ApplicationLifecycle::start(setup()).await.unwrap();
    assert_eq!(app.presenter().settings.voice.volume.get().get(), 37);
    assert_eq!(
        app.presenter()
            .settings
            .characters
            .for_character(CharacterId::Kind)
            .reply
            .get(),
        PresetSelection::Specific(id)
    );
    let (draft, _) = app.presenter().presets.create_unconfigured().unwrap();
    assert!(
        app.presenter()
            .settings
            .presets
            .active
            .set(Some(draft))
            .is_err()
    );
    app.presenter().presets.delete(draft).unwrap();
    assert!(app.presenter().presets.delete(id).is_err());
    assert_eq!(app.presenter().settings.presets.active.get(), Some(id));
    assert!(matches!(
        app.presenter()
            .conversation
            .snapshot(CharacterId::Crazy)
            .await
            .unwrap()
            .model,
        Err(PresetCatalogError::MissingCredential(_))
    ));
    app.shutdown().await.unwrap();
    std::fs::remove_dir_all(directory).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn conversation_clear_preview_is_guarded_and_does_not_clear_other_characters() {
    use neuromita::{
        presentation::{ConversationChange, ConversationError},
        request::UserInput,
    };
    let _serial = CORE_TEST_MUTEX.lock().await;
    let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
        preset("http://127.0.0.1:1/v1beta/"),
        ResponseGenerator::new([
            Arc::new(GeminiProvider::new().unwrap()) as Arc<dyn GenerationProvider>
        ])
        .unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    ))
    .await
    .unwrap();
    let api = app.presenter();
    api.characters
        .observe(CharacterId::Crazy, UserInput::new("first".into()).unwrap())
        .await
        .unwrap();
    api.characters
        .observe(CharacterId::Kind, UserInput::new("private".into()).unwrap())
        .await
        .unwrap();
    let stale = api
        .conversation
        .preview_change(CharacterId::Crazy, ConversationChange::ClearMessages)
        .await
        .unwrap();
    api.characters
        .observe(CharacterId::Crazy, UserInput::new("second".into()).unwrap())
        .await
        .unwrap();
    assert!(matches!(
        api.conversation.apply_change(stale),
        Err(ConversationError::StalePreview)
    ));
    let preview = api
        .conversation
        .preview_change(CharacterId::Crazy, ConversationChange::ClearMessages)
        .await
        .unwrap();
    assert_eq!(preview.message_count(), 2);
    api.conversation.apply_change(preview).unwrap();
    assert!(
        api.conversation
            .snapshot(CharacterId::Crazy)
            .await
            .unwrap()
            .messages
            .is_empty()
    );
    assert_eq!(
        api.conversation
            .snapshot(CharacterId::Kind)
            .await
            .unwrap()
            .messages
            .len(),
        1
    );
    let reset = api
        .conversation
        .preview_change(CharacterId::Crazy, ConversationChange::ResetContext)
        .await
        .unwrap();
    api.conversation.apply_change(reset).unwrap();
    app.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn conversation_single_message_hide_checks_event_identity_observer_and_timeline_anchor() {
    use neuromita::{
        presentation::{ConversationChange, ConversationError},
        request::UserInput,
    };
    let _serial = CORE_TEST_MUTEX.lock().await;
    let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
        preset("http://127.0.0.1:1/v1beta/"),
        ResponseGenerator::new([
            Arc::new(GeminiProvider::new().unwrap()) as Arc<dyn GenerationProvider>
        ])
        .unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    ))
    .await
    .unwrap();
    let api = app.presenter();
    api.characters
        .observe(CharacterId::Crazy, UserInput::new("first".into()).unwrap())
        .await
        .unwrap();
    api.characters
        .observe(CharacterId::Kind, UserInput::new("private".into()).unwrap())
        .await
        .unwrap();
    let first = api.conversation.snapshot(CharacterId::Crazy).await.unwrap();
    let target = first.messages[0].event_id;
    let private = api.conversation.snapshot(CharacterId::Kind).await.unwrap();
    let foreign = private.messages[0].event_id;
    assert!(matches!(
        api.conversation
            .preview_change(CharacterId::Crazy, ConversationChange::HideMessage(foreign))
            .await,
        Err(ConversationError::MessageNotVisible)
    ));
    assert_eq!(
        api.conversation
            .snapshot(CharacterId::Crazy)
            .await
            .unwrap()
            .at,
        first.at,
        "unauthorized preview must not write a Timeline fact"
    );
    let stale = api
        .conversation
        .preview_change(CharacterId::Crazy, ConversationChange::HideMessage(target))
        .await
        .unwrap();
    assert_eq!(stale.message_count(), 1);
    api.characters
        .observe(CharacterId::Crazy, UserInput::new("second".into()).unwrap())
        .await
        .unwrap();
    assert!(matches!(
        api.conversation.apply_change(stale),
        Err(ConversationError::StalePreview)
    ));
    let fresh = api
        .conversation
        .preview_change(CharacterId::Crazy, ConversationChange::HideMessage(target))
        .await
        .unwrap();
    assert_eq!(fresh.message_count(), 1);
    api.conversation.apply_change(fresh).unwrap();
    let visible = api.conversation.snapshot(CharacterId::Crazy).await.unwrap();
    assert_eq!(visible.messages.len(), 1);
    assert_ne!(visible.messages[0].event_id, target);
    assert_eq!(visible.messages[0].content, "second");
    let after_other = api.conversation.snapshot(CharacterId::Kind).await.unwrap();
    assert_eq!(after_other.messages.len(), private.messages.len());
    assert_eq!(after_other.messages[0].event_id, foreign);
    assert!(matches!(
        api.conversation
            .preview_change(CharacterId::Crazy, ConversationChange::HideMessage(target))
            .await,
        Err(ConversationError::MessageNotVisible)
    ));
    app.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn conversation_history_page_is_bounded_observer_scoped_and_rejects_stale_prefix() {
    use neuromita::{presentation::ConversationError, request::UserInput};
    let _serial = CORE_TEST_MUTEX.lock().await;
    let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
        preset("http://127.0.0.1:1/v1beta/"),
        ResponseGenerator::new([
            Arc::new(GeminiProvider::new().unwrap()) as Arc<dyn GenerationProvider>
        ])
        .unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    ))
    .await
    .unwrap();
    let api = app.presenter();
    for i in 0..205 {
        api.characters
            .observe(
                CharacterId::Crazy,
                UserInput::new(format!("history-{i}")).unwrap(),
            )
            .await
            .unwrap();
    }
    api.characters
        .observe(
            CharacterId::Kind,
            UserInput::new("private-not-for-crazy".into()).unwrap(),
        )
        .await
        .unwrap();
    let active = api.selection.snapshot();
    let settings_history = api
        .conversation
        .character_history_page(CharacterId::Kind, None, 0)
        .await
        .unwrap();
    assert_eq!(settings_history.character, CharacterId::Kind);
    assert_eq!(settings_history.total, 1);
    assert_eq!(
        settings_history.messages[0].content,
        "private-not-for-crazy"
    );
    assert_eq!(api.selection.snapshot(), active);
    let snapshot = api.conversation.snapshot(CharacterId::Crazy).await.unwrap();
    assert_eq!(snapshot.messages.len(), 205);
    let older = api
        .conversation
        .history_page(CharacterId::Crazy, snapshot.at, snapshot.selection, 200)
        .await
        .unwrap();
    assert_eq!(older.total, 205);
    assert_eq!(older.messages.len(), 5);
    assert_eq!(older.messages[0].content, "history-0");
    assert_eq!(older.messages[4].content, "history-4");
    assert!(
        older
            .messages
            .iter()
            .all(|message| message.content != "private-not-for-crazy")
    );
    let repeated = api
        .conversation
        .history_page(CharacterId::Crazy, snapshot.at, snapshot.selection, 200)
        .await
        .unwrap();
    assert_eq!(older.messages, repeated.messages);
    let tail = api
        .conversation
        .history_page(CharacterId::Crazy, snapshot.at, snapshot.selection, 0)
        .await
        .unwrap();
    assert_eq!(tail.messages.len(), 200);
    assert_eq!(tail.messages[0].content, "history-5");
    let fence = neuromita::request::TimelineFence {
        at: snapshot.at,
        selection: snapshot.selection,
    };
    let export = api
        .conversation
        .export_visible_history(CharacterId::Crazy, fence)
        .await
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&export).unwrap();
    assert_eq!(json["format"], "neuromita-visible-history-text");
    assert_eq!(json["messages"].as_array().unwrap().len(), 205);
    assert!(!String::from_utf8_lossy(&export).contains("private-not-for-crazy"));
    let target = older.messages[0].event_id;
    let preview = api
        .conversation
        .preview_history_change(
            CharacterId::Crazy,
            fence,
            neuromita::presentation::ConversationChange::HideMessage(target),
        )
        .await
        .unwrap();
    api.conversation.apply_change(preview).unwrap();
    assert!(matches!(
        api.conversation
            .character_history_page(
                CharacterId::Crazy,
                Some((snapshot.at, snapshot.selection)),
                200
            )
            .await,
        Err(ConversationError::StalePreview)
    ));
    assert!(matches!(
        api.conversation
            .export_visible_history(CharacterId::Crazy, fence)
            .await,
        Err(ConversationError::StalePreview)
    ));
    assert!(matches!(
        api.conversation
            .preview_history_change(
                CharacterId::Crazy,
                fence,
                neuromita::presentation::ConversationChange::ClearMessages
            )
            .await,
        Err(ConversationError::StalePreview)
    ));
    assert_eq!(api.selection.snapshot(), active);
    let current = api.conversation.snapshot(CharacterId::Crazy).await.unwrap();
    let after_hide = api
        .conversation
        .history_page(CharacterId::Crazy, current.at, current.selection, 200)
        .await
        .unwrap();
    assert_eq!(after_hide.total, 204);
    assert_eq!(after_hide.messages.len(), 4);
    assert!(!after_hide.messages.iter().any(|m| m.event_id == target));
    app.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn conversation_single_message_revision_is_text_only_observer_scoped_and_anchor_atomic() {
    use neuromita::{
        presentation::{ConversationChange, ConversationError},
        request::UserInput,
    };
    let _serial = CORE_TEST_MUTEX.lock().await;
    let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
        preset("http://127.0.0.1:1/v1beta/"),
        ResponseGenerator::new([
            Arc::new(GeminiProvider::new().unwrap()) as Arc<dyn GenerationProvider>
        ])
        .unwrap(),
        limits(),
        "127.0.0.1:0".parse().unwrap(),
    ))
    .await
    .unwrap();
    let api = app.presenter();
    api.characters
        .observe(
            CharacterId::Crazy,
            UserInput::new("original".into()).unwrap(),
        )
        .await
        .unwrap();
    api.characters
        .observe(CharacterId::Kind, UserInput::new("private".into()).unwrap())
        .await
        .unwrap();
    let original = api.conversation.snapshot(CharacterId::Crazy).await.unwrap();
    let target = original.messages[0].event_id;
    let other = api.conversation.snapshot(CharacterId::Kind).await.unwrap();
    let foreign = other.messages[0].event_id;
    assert!(matches!(
        api.conversation
            .preview_change(
                CharacterId::Crazy,
                ConversationChange::ReviseMessage(foreign, "unauthorized".into())
            )
            .await,
        Err(ConversationError::MessageNotVisible)
    ));
    assert!(matches!(
        api.conversation
            .preview_change(
                CharacterId::Crazy,
                ConversationChange::ReviseMessage(target, "  ".into())
            )
            .await,
        Err(ConversationError::InvalidMessageEdit)
    ));
    let stale = api
        .conversation
        .preview_change(
            CharacterId::Crazy,
            ConversationChange::ReviseMessage(target, "stale".into()),
        )
        .await
        .unwrap();
    api.characters
        .observe(CharacterId::Crazy, UserInput::new("newer".into()).unwrap())
        .await
        .unwrap();
    assert!(matches!(
        api.conversation.apply_change(stale),
        Err(ConversationError::StalePreview)
    ));
    let fresh = api
        .conversation
        .preview_change(
            CharacterId::Crazy,
            ConversationChange::ReviseMessage(target, "revised".into()),
        )
        .await
        .unwrap();
    assert_eq!(fresh.message_count(), 1);
    api.conversation.apply_change(fresh).unwrap();
    let updated = api.conversation.snapshot(CharacterId::Crazy).await.unwrap();
    assert_eq!(updated.messages.len(), 2);
    assert_eq!(updated.messages[0].event_id, target);
    assert_eq!(updated.messages[0].content, "revised");
    assert_eq!(updated.messages[1].content, "newer");
    let unaffected = api.conversation.snapshot(CharacterId::Kind).await.unwrap();
    assert_eq!(unaffected.messages[0].event_id, foreign);
    assert_eq!(unaffected.messages[0].content, "private");
    app.shutdown().await.unwrap();
}
