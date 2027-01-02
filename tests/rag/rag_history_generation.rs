use std::{num::NonZeroUsize, sync::Arc, time::Duration};

use neuromita::{
    api::ChatApi,
    app::{ApplicationConfig, ApplicationLifecycle, RuntimeLimits},
    character::CharacterId,
    generation::{
        GenerationError, GenerationInput, GenerationPreset, GenerationProvider, ProviderFuture,
        ProviderKind, ProviderTemplate, ResponseGenerator, StructuredResponse,
        gemini::{GeminiTemplate, GenerationSettings},
    },
    knowledge::KnowledgeRetrieval,
    request::{
        InitiateRequest, ReplyRequest, RequestOutcome, RequestSource, RequestState, UserInput,
    },
    settings::{
        HistoryGenerationMode, HistoryGenerationSettings, HistoryQueryRole, HistoryQueryTail,
        SettingsApi,
    },
};
use tokio::{
    sync::{mpsc, oneshot},
    time::timeout,
};

use crate::core_runtime::TEST_LOCK as ONE_APP;

struct ProviderCall {
    input: GenerationInput,
    reply: oneshot::Sender<String>,
}
struct ControlledProvider(mpsc::UnboundedSender<ProviderCall>);
impl GenerationProvider for ControlledProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Gemini
    }
    fn generate(&self, input: GenerationInput, _: ProviderTemplate) -> ProviderFuture<'_> {
        Box::pin(async move {
            let (reply, receive) = oneshot::channel();
            self.0
                .send(ProviderCall { input, reply })
                .map_err(|_| GenerationError::Transport("provider observation closed".into()))?;
            let text = receive
                .await
                .map_err(|_| GenerationError::Transport("provider cancelled".into()))?;
            Ok(StructuredResponse::spoken(text))
        })
    }
}
fn config(sender: mpsc::UnboundedSender<ProviderCall>) -> ApplicationConfig {
    let preset = GenerationPreset::new(ProviderTemplate::Gemini(
        GeminiTemplate::google(
            "test",
            "unused",
            GenerationSettings::new(0.0, 128, Duration::from_secs(5)).unwrap(),
        )
        .unwrap(),
    ));
    let size = |n| NonZeroUsize::new(n).unwrap();
    let mut config = ApplicationConfig::minimal(
        preset,
        ResponseGenerator::new([
            Arc::new(ControlledProvider(sender)) as Arc<dyn GenerationProvider>
        ])
        .unwrap(),
        RuntimeLimits {
            request_queue: size(4),
            discovery_buffer: size(8),
            character_commands: size(16),
            presenter_updates: size(8),
            retained_finished: size(8),
        },
        "127.0.0.1:0".parse().unwrap(),
    );
    config.knowledge = KnowledgeRetrieval::lexical();
    config
}
async fn next_call(receiver: &mut mpsc::UnboundedReceiver<ProviderCall>) -> ProviderCall {
    timeout(Duration::from_secs(5), receiver.recv())
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn generation_history_is_opt_in_captured_at_admission_and_scoped_to_live_character() {
    let _lock = ONE_APP.lock().await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let app = ApplicationLifecycle::start(config(tx)).await.unwrap();
    assert_eq!(
        SettingsApi::snapshot::<HistoryGenerationSettings>()
            .unwrap()
            .value
            .mode,
        HistoryGenerationMode::Off
    );
    let first = ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("Jasmine tea is only for Crazy".into()).unwrap(),
    )
    .unwrap();
    let handle = ChatApi::reply(ReplyRequest::new(
        CharacterId::Crazy,
        first,
        RequestSource::Presenter,
    ))
    .unwrap();
    let call = next_call(&mut calls).await;
    assert!(
        !call
            .input
            .prepared_knowledge
            .as_deref()
            .unwrap_or("")
            .contains("[RETRIEVED TIMELINE EVIDENCE]")
    );
    call.reply.send("Okay".into()).unwrap();
    let finished = timeout(Duration::from_secs(5), handle.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        finished.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));

    let previous = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
    let selected = HistoryGenerationSettings {
        mode: HistoryGenerationMode::Keyword,
        active_messages: 1,
        ..previous.value
    };
    SettingsApi::replace(previous.revision, selected).unwrap();
    let handle = ChatApi::initiate(InitiateRequest::new(
        CharacterId::Crazy,
        "Jasmine tea",
        RequestSource::Presenter,
    ))
    .unwrap();
    let admitted = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
    SettingsApi::replace(
        admitted.revision,
        HistoryGenerationSettings {
            mode: HistoryGenerationMode::Off,
            ..admitted.value
        },
    )
    .unwrap();
    let call = next_call(&mut calls).await;
    let evidence = call.input.prepared_knowledge.as_deref().unwrap_or("");
    assert!(
        evidence.contains("[RETRIEVED TIMELINE EVIDENCE]"),
        "{evidence}"
    );
    assert!(evidence.contains(&first.0.to_string()));
    assert!(evidence.contains("Jasmine tea is only for Crazy"));
    assert!(!evidence.contains("[FORGOTTEN]"));
    let window = call.input.history_window.as_ref().unwrap();
    assert!(window.is_archived(first));
    assert!(!window.is_active(first));
    call.reply.send("Confirmed".into()).unwrap();
    let finished = timeout(Duration::from_secs(5), handle.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        finished.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));

    let on = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
    SettingsApi::replace(
        on.revision,
        HistoryGenerationSettings {
            mode: HistoryGenerationMode::Keyword,
            ..on.value
        },
    )
    .unwrap();
    let other = ChatApi::initiate(InitiateRequest::new(
        CharacterId::Kind,
        "tea",
        RequestSource::Presenter,
    ))
    .unwrap();
    let call = next_call(&mut calls).await;
    assert!(
        !call
            .input
            .prepared_knowledge
            .as_deref()
            .unwrap_or("")
            .contains("Jasmine tea is only for Crazy")
    );
    call.reply.send("No private facts".into()).unwrap();
    let result = timeout(Duration::from_secs(5), other.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        result.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    app.shutdown().await.unwrap();
}

#[tokio::test]
async fn archived_messages_cannot_supply_their_own_search_terms() {
    let _lock = ONE_APP.lock().await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let app = ApplicationLifecycle::start(config(tx)).await.unwrap();
    let previous = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
    SettingsApi::replace(
        previous.revision,
        HistoryGenerationSettings {
            mode: HistoryGenerationMode::Keyword,
            active_messages: 1,
            max_results: 1,
            query_tail: None,
            ..previous.value
        },
    )
    .unwrap();
    let publish = |text: &str| {
        ChatApi::publish_message(CharacterId::Crazy, UserInput::new(text.into()).unwrap()).unwrap()
    };
    let target = publish("Orchid growing in the garden");
    let other = publish("Jasmine tea sugar cinnamon kettle");
    let focus = publish("Orchid");
    let request = ChatApi::reply(ReplyRequest::new(
        CharacterId::Crazy,
        focus,
        RequestSource::Presenter,
    ))
    .unwrap();
    let call = next_call(&mut calls).await;
    let evidence = call.input.prepared_knowledge.clone().unwrap_or_default();
    call.reply.send("Confirmed".into()).unwrap();
    assert!(matches!(
        timeout(Duration::from_secs(5), request.wait())
            .await
            .unwrap()
            .unwrap()
            .state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    app.shutdown().await.unwrap();
    assert!(evidence.contains(&target.0.to_string()), "{evidence}");
    assert!(!evidence.contains(&other.0.to_string()), "{evidence}");
}

#[tokio::test]
async fn configured_query_tail_selects_archived_evidence_from_active_dialogue_roles() {
    let _lock = ONE_APP.lock().await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let app = ApplicationLifecycle::start(config(tx)).await.unwrap();
    let character = CharacterId::Crazy;

    for text in [
        "Aquamarine was hidden under the bench",
        "Cardamom was stored in the cupboard",
        "The sun is setting",
        "Time for a short break",
        "Look over there",
        "Back in a minute",
        "Almost ready",
        "Let's continue",
    ] {
        ChatApi::publish_message(character, UserInput::new(text.into()).unwrap()).unwrap();
    }
    let cue =
        ChatApi::publish_message(character, UserInput::new("Aquamarine".into()).unwrap()).unwrap();
    let request =
        ChatApi::reply(ReplyRequest::new(character, cue, RequestSource::Presenter)).unwrap();
    next_call(&mut calls)
        .await
        .reply
        .send("Cardamom".into())
        .unwrap();
    let finished = timeout(Duration::from_secs(5), request.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        finished.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));

    for (role, messages, max_chars, finds_player, finds_mita) in [
        (HistoryQueryRole::Player, 1, 1200, true, false),
        (HistoryQueryRole::Player, 1, 5, false, false),
        (HistoryQueryRole::Assistant, 3, 1200, false, true),
        (HistoryQueryRole::Conversation, 0, 1200, false, false),
    ] {
        let settings = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
        SettingsApi::replace(
            settings.revision,
            HistoryGenerationSettings {
                mode: HistoryGenerationMode::Keyword,
                query_tail: Some(HistoryQueryTail {
                    role,
                    messages,
                    max_chars_per_message: max_chars,
                }),
                ..settings.value
            },
        )
        .unwrap();
        let request = ChatApi::initiate(InitiateRequest::new(
            character,
            "Remind me",
            RequestSource::Presenter,
        ))
        .unwrap();
        let call = next_call(&mut calls).await;
        let evidence = call.input.prepared_knowledge.as_deref().unwrap_or("");
        assert_eq!(
            evidence.contains("hidden under the bench"),
            finds_player,
            "{role:?}: {evidence}"
        );
        assert_eq!(
            evidence.contains("stored in the cupboard"),
            finds_mita,
            "{role:?}: {evidence}"
        );
        call.reply.send("Understood".into()).unwrap();
        let finished = timeout(Duration::from_secs(5), request.wait())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            finished.state,
            RequestState::Finished(RequestOutcome::Success(_))
        ));
    }
    app.shutdown().await.unwrap();
}

#[tokio::test]
async fn vector_generation_requires_backend_and_does_not_silently_fall_back() {
    let _lock = ONE_APP.lock().await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let app = ApplicationLifecycle::start(config(tx)).await.unwrap();
    let settings = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
    SettingsApi::replace(
        settings.revision,
        HistoryGenerationSettings {
            mode: HistoryGenerationMode::Vector,
            ..settings.value
        },
    )
    .unwrap();
    ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("Jasmine tea".into()).unwrap(),
    )
    .unwrap();
    let request = ChatApi::initiate(InitiateRequest::new(
        CharacterId::Crazy,
        "jasmine tea",
        RequestSource::Presenter,
    ))
    .unwrap();
    let finished = timeout(Duration::from_secs(5), request.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(
            finished.state,
            RequestState::Finished(RequestOutcome::TextGenerationFailed(
                GenerationError::Retrieval(_)
            ))
        ),
        "{:?}",
        finished.state
    );
    assert!(
        calls.try_recv().is_err(),
        "provider invoked after unavailable vector backend"
    );
    use neuromita::request::{DiagnosticOutcome, DiagnosticScope, FailureStage};
    let scope = DiagnosticScope::owner(CharacterId::Crazy, RequestSource::Presenter);
    let diagnostics = ChatApi::diagnostics_for(scope).unwrap();
    let record = diagnostics.request(request.id()).unwrap();
    assert!(matches!(
        record.trace.view().outcome,
        Some(DiagnosticOutcome::Failed {
            stage: FailureStage::ContextRetrieval,
            ..
        })
    ));
    app.shutdown().await.unwrap();
}

#[tokio::test]
async fn python_profile_limits_reach_the_provider_across_lexical_routes() {
    let _lock = ONE_APP.lock().await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let app = ApplicationLifecycle::start(config(tx)).await.unwrap();
    for index in 0..85 {
        ChatApi::publish_message(
            CharacterId::Crazy,
            UserInput::new(format!("jasmine garden {index}")).unwrap(),
        )
        .unwrap();
    }
    let previous = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
    SettingsApi::replace(
        previous.revision,
        HistoryGenerationSettings {
            active_messages: 35,
            limit_without_retrieval: true,
            ..previous.value
        },
    )
    .unwrap();
    let handle = ChatApi::initiate(InitiateRequest::new(
        CharacterId::Crazy,
        "jasmine",
        RequestSource::Presenter,
    ))
    .unwrap();
    let call = next_call(&mut calls).await;
    assert_eq!(
        call.input.history_window.as_ref().unwrap().archived_count(),
        50
    );
    assert!(
        !call
            .input
            .prepared_knowledge
            .as_deref()
            .unwrap_or("")
            .contains("event=")
    );
    call.reply.send("Confirmed".into()).unwrap();
    handle.wait().await.unwrap();
    for mode in [HistoryGenerationMode::Keyword, HistoryGenerationMode::Fts] {
        for limit in [8, 20, 50, 75] {
            let previous = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
            SettingsApi::replace(
                previous.revision,
                HistoryGenerationSettings {
                    mode,
                    active_messages: 1,
                    max_results: limit,
                    ..previous.value
                },
            )
            .unwrap();
            let handle = ChatApi::initiate(InitiateRequest::new(
                CharacterId::Crazy,
                "jasmine",
                RequestSource::Presenter,
            ))
            .unwrap();
            let call = next_call(&mut calls).await;
            let evidence = call.input.prepared_knowledge.as_deref().unwrap_or("");
            let count = evidence
                .lines()
                .filter(|line| line.starts_with("event="))
                .count();
            call.reply.send("Confirmed".into()).unwrap();
            let finished = timeout(Duration::from_secs(5), handle.wait())
                .await
                .unwrap()
                .unwrap();
            assert!(matches!(
                finished.state,
                RequestState::Finished(RequestOutcome::Success(_))
            ));
            assert_eq!(count, usize::from(limit), "{mode:?}");
        }
    }
    app.shutdown().await.unwrap();
}

#[test]
fn generation_history_defaults_off_and_rejects_invalid_budgets() {
    let settings = HistoryGenerationSettings::default();
    assert_eq!(settings.mode, HistoryGenerationMode::Off);
    assert!(settings.validate().is_ok());
    assert!(
        HistoryGenerationSettings {
            max_results: 0,
            ..settings
        }
        .validate()
        .is_err()
    );
    assert!(
        HistoryGenerationSettings {
            max_content_chars: 4001,
            ..settings
        }
        .validate()
        .is_err()
    );
    assert!(
        HistoryGenerationSettings {
            active_messages: 0,
            ..settings
        }
        .validate()
        .is_err()
    );
    assert!(
        HistoryGenerationSettings {
            active_messages: 65,
            ..settings
        }
        .validate()
        .is_err()
    );
    let deserialized: HistoryGenerationSettings = serde_json::from_str("{}").unwrap();
    assert_eq!(deserialized, settings);
}

#[tokio::test]
async fn private_conversations_can_finish_in_reverse_order_with_history_enabled() {
    let _lock = ONE_APP.lock().await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let app = ApplicationLifecycle::start(config(tx)).await.unwrap();
    let settings = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
    SettingsApi::replace(
        settings.revision,
        HistoryGenerationSettings {
            mode: HistoryGenerationMode::Keyword,
            ..settings.value
        },
    )
    .unwrap();
    let ask = |id, text: &str| {
        let input = ChatApi::publish_message(id, UserInput::new(text.into()).unwrap()).unwrap();
        ChatApi::reply(ReplyRequest::new(id, input, RequestSource::Presenter)).unwrap()
    };
    let first = ask(CharacterId::Crazy, "Private question about tea");
    let tea = next_call(&mut calls).await;
    assert!(tea.input.history_window.is_some());
    let second = ask(CharacterId::Kind, "Private question about coffee");
    let coffee = next_call(&mut calls).await;
    for (call, reply, request) in [(coffee, "Coffee", second), (tea, "Tea", first)] {
        call.reply.send(reply.into()).unwrap();
        let result = timeout(Duration::from_secs(5), request.wait())
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(
                result.state,
                RequestState::Finished(RequestOutcome::Success(_))
            ),
            "{:?}",
            result.state
        );
    }
    for id in [CharacterId::Crazy, CharacterId::Kind] {
        assert_eq!(
            app.character(id)
                .unwrap()
                .state()
                .await
                .unwrap()
                .accepted_replies,
            1
        );
    }
    app.shutdown().await.unwrap();
}

#[tokio::test]
async fn timeline_change_before_provider_reply_rejects_selected_history_at_acceptance() {
    let _lock = ONE_APP.lock().await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let app = ApplicationLifecycle::start(config(tx)).await.unwrap();
    let settings = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
    SettingsApi::replace(
        settings.revision,
        HistoryGenerationSettings {
            mode: HistoryGenerationMode::Keyword,
            ..settings.value
        },
    )
    .unwrap();
    let first = ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("Tea on the balcony".into()).unwrap(),
    )
    .unwrap();
    let request = ChatApi::reply(ReplyRequest::new(
        CharacterId::Crazy,
        first,
        RequestSource::Presenter,
    ))
    .unwrap();
    let call = next_call(&mut calls).await;
    assert!(call.input.history_window.is_some());
    assert!(
        call.input
            .prepared_knowledge
            .as_deref()
            .unwrap_or("")
            .find("[RETRIEVED TIMELINE EVIDENCE]")
            .is_none()
    );
    ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("Context changed before response".into()).unwrap(),
    )
    .unwrap();
    let _ = call.reply.send("must not accept".into());
    let finished = timeout(Duration::from_secs(5), request.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(
        !matches!(
            finished.state,
            RequestState::Finished(RequestOutcome::Success(_))
        ),
        "{:?}",
        finished.state
    );
    assert_eq!(
        app.character(CharacterId::Crazy)
            .unwrap()
            .state()
            .await
            .unwrap()
            .accepted_replies,
        0
    );
    app.shutdown().await.unwrap();
}

#[cfg(feature = "sqlite-system")]
#[tokio::test]
async fn user_selected_fts_reaches_the_live_provider_with_scoped_bm25_evidence() {
    let _lock = ONE_APP.lock().await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let app = ApplicationLifecycle::start(config(tx)).await.unwrap();
    let settings = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
    SettingsApi::replace(
        settings.revision,
        HistoryGenerationSettings {
            mode: HistoryGenerationMode::Fts,
            active_messages: 1,
            ..settings.value
        },
    )
    .unwrap();
    let event = ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("Jasmine and pine needles".into()).unwrap(),
    )
    .unwrap();
    ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("Today's plans".into()).unwrap(),
    )
    .unwrap();
    let request = ChatApi::initiate(InitiateRequest::new(
        CharacterId::Crazy,
        "Jasmine pine",
        RequestSource::Presenter,
    ))
    .unwrap();
    let call = next_call(&mut calls).await;
    let evidence = call.input.prepared_knowledge.as_deref().unwrap_or("");
    assert!(evidence.contains(&event.0.to_string()));
    assert!(evidence.contains("Jasmine and pine needles"));
    call.reply.send("Found".into()).unwrap();
    let result = timeout(Duration::from_secs(5), request.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(
            result.state,
            RequestState::Finished(RequestOutcome::Success(_))
        ),
        "{:?}",
        result.state
    );
    app.shutdown().await.unwrap();
}

struct PausedEmbedding {
    space: neuromita::knowledge::embedding::EmbeddingSpace,
    started: Arc<tokio::sync::Notify>,
    resume: Arc<tokio::sync::Notify>,
}
impl neuromita::knowledge::embedding::EmbeddingProvider for PausedEmbedding {
    fn space(&self) -> &neuromita::knowledge::embedding::EmbeddingSpace {
        &self.space
    }
    fn embed(
        &self,
        purpose: neuromita::knowledge::embedding::EmbeddingPurpose,
        _: String,
    ) -> neuromita::knowledge::embedding::EmbeddingFuture<
        '_,
        neuromita::knowledge::embedding::Embedding,
    > {
        Box::pin(async move {
            if purpose == neuromita::knowledge::embedding::EmbeddingPurpose::Query {
                self.started.notify_one();
                self.resume.notified().await;
            }
            neuromita::knowledge::embedding::Embedding::new(vec![1.0, 0.0], &self.space)
        })
    }
}

#[tokio::test]
async fn changing_timeline_during_vector_search_cancels_before_provider_invocation() {
    let _lock = ONE_APP.lock().await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let provider = Arc::new(PausedEmbedding {
        space: neuromita::knowledge::embedding::EmbeddingSpace::new("fixture", "paused", "v1", 2)
            .unwrap(),
        started: Arc::new(tokio::sync::Notify::new()),
        resume: Arc::new(tokio::sync::Notify::new()),
    });
    let mut config = config(tx);
    config.knowledge = KnowledgeRetrieval::semantic(Arc::new(
        neuromita::knowledge::semantic_memory::SemanticMemoryRetriever::new(provider.clone(), 16)
            .unwrap(),
    ));
    let app = ApplicationLifecycle::start(config).await.unwrap();
    let settings = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
    SettingsApi::replace(
        settings.revision,
        HistoryGenerationSettings {
            mode: HistoryGenerationMode::Vector,
            active_messages: 1,
            ..settings.value
        },
    )
    .unwrap();
    let _source = ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("Tea on balcony".into()).unwrap(),
    )
    .unwrap();
    let current = ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("New topic before search".into()).unwrap(),
    )
    .unwrap();
    let request = ChatApi::reply(ReplyRequest::new(
        CharacterId::Crazy,
        current,
        RequestSource::Presenter,
    ))
    .unwrap();
    timeout(Duration::from_secs(5), provider.started.notified())
        .await
        .unwrap();
    ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("New Timeline revision".into()).unwrap(),
    )
    .unwrap();
    provider.resume.notify_one();
    let finished = timeout(Duration::from_secs(5), request.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(
        !matches!(
            finished.state,
            RequestState::Finished(RequestOutcome::Success(_))
        ),
        "{:?}",
        finished.state
    );
    assert!(calls.try_recv().is_err(), "LLM saw stale vector evidence");
    assert_eq!(
        app.character(CharacterId::Crazy)
            .unwrap()
            .state()
            .await
            .unwrap()
            .accepted_replies,
        0
    );
    app.shutdown().await.unwrap();
}

#[tokio::test]
async fn generation_renderer_rejects_forged_content_and_cross_character_source_identity() {
    use neuromita::knowledge::{
        history_generation::{HistoryEvidenceError, render_history_evidence},
        history_retrieval::{HistorySearchConfig, search_history},
    };
    let _lock = ONE_APP.lock().await;
    let (tx, _) = mpsc::unbounded_channel();
    let app = ApplicationLifecycle::start(config(tx)).await.unwrap();
    ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("My book is in the library".into()).unwrap(),
    )
    .unwrap();
    let owner = app.character(CharacterId::Crazy).unwrap();
    let context = owner.get_context(app.at()).await.unwrap();
    let result = search_history(
        CharacterId::Crazy,
        &context.view,
        "library",
        HistorySearchConfig::default(),
    )
    .unwrap();
    assert!(
        render_history_evidence(CharacterId::Crazy, &context.view, &result, 4, 1200)
            .unwrap()
            .unwrap()
            .contains("My book")
    );
    let mut changed = result;
    changed.hits[0].content = "forged message".into();
    assert_eq!(
        render_history_evidence(CharacterId::Crazy, &context.view, &changed, 4, 1200),
        Err(HistoryEvidenceError::InvalidEvidence)
    );
    changed.hits[0].content = "My book is in the library".into();
    changed.hits[0].key.character = CharacterId::Kind;
    assert_eq!(
        render_history_evidence(CharacterId::Crazy, &context.view, &changed, 4, 1200),
        Err(HistoryEvidenceError::InvalidEvidence)
    );
    assert_eq!(
        render_history_evidence(CharacterId::Kind, &context.view, &changed, 4, 1200),
        Err(HistoryEvidenceError::StaleSelection)
    );
    app.shutdown().await.unwrap();
}

#[tokio::test]
async fn lexical_generation_fuses_memory_and_archived_history_under_one_result_budget() {
    use neuromita::{
        api::CharacterApi,
        memory::{MemoryCommand, MemoryId, MemoryPriority, MemoryRecord},
    };

    let _lock = ONE_APP.lock().await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let app = ApplicationLifecycle::start(config(tx)).await.unwrap();
    let owner = CharacterApi::get(CharacterId::Crazy).unwrap();
    let first_memory = MemoryRecord::fact(
        MemoryId::new(),
        MemoryPriority::Critical,
        "Jasmine tea is the preferred evening drink",
    );
    let second_memory = MemoryRecord::fact(
        MemoryId::new(),
        MemoryPriority::Low,
        "Jasmine tea is available in the pantry",
    );
    let selected_memory_id = first_memory.id;
    let excluded_memory_id = second_memory.id;
    owner
        .edit_memories(
            owner.memories().await.unwrap(),
            vec![
                MemoryCommand::ImportRecord {
                    record: first_memory,
                },
                MemoryCommand::ImportRecord {
                    record: second_memory,
                },
            ],
        )
        .await
        .unwrap();
    let archived = ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("Jasmine tea was shared on the balcony".into()).unwrap(),
    )
    .unwrap();
    ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("Current unrelated topic".into()).unwrap(),
    )
    .unwrap();
    let settings = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
    SettingsApi::replace(
        settings.revision,
        HistoryGenerationSettings {
            mode: HistoryGenerationMode::Keyword,
            max_results: 2,
            active_messages: 1,
            ..settings.value
        },
    )
    .unwrap();
    let request = ChatApi::initiate(InitiateRequest::new(
        CharacterId::Crazy,
        "Jasmine",
        RequestSource::Presenter,
    ))
    .unwrap();
    let call = next_call(&mut calls).await;
    let evidence = call.input.prepared_knowledge.as_deref().unwrap_or("");
    assert!(
        evidence.contains(&selected_memory_id.0.to_string()),
        "{evidence}"
    );
    assert!(evidence.contains(&archived.0.to_string()), "{evidence}");
    assert!(
        !evidence.contains(&excluded_memory_id.0.to_string()),
        "{evidence}"
    );
    assert_eq!(evidence.matches("[LONG-TERM MEMORY]").count(), 1);
    assert_eq!(evidence.matches("[RETRIEVED TIMELINE EVIDENCE]").count(), 1);
    assert!(
        call.input
            .history_window
            .as_ref()
            .unwrap()
            .is_archived(archived)
    );
    call.reply.send("Both selected".into()).unwrap();
    let done = timeout(Duration::from_secs(5), request.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        done.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    app.shutdown().await.unwrap();
}

#[cfg(feature = "sqlite-system")]
#[tokio::test]
async fn fts_generation_fuses_memory_and_archived_history_without_keyword_fallback() {
    verify_lexical_pair(HistoryGenerationMode::Fts).await;
}

#[cfg(feature = "sqlite-system")]
#[tokio::test]
async fn keyword_fts_fuses_both_methods_for_memory_and_archived_history_without_embeddings() {
    verify_lexical_pair(HistoryGenerationMode::KeywordFts).await;
}

#[cfg(feature = "sqlite-system")]
async fn verify_lexical_pair(mode: HistoryGenerationMode) {
    verify_sources(mode, true, true).await;
}

#[cfg(feature = "sqlite-system")]
#[tokio::test]
async fn rag_sources_filter_candidates_before_scoring() {
    for (memory, history) in [(true, false), (false, true), (false, false)] {
        verify_sources(HistoryGenerationMode::KeywordFts, memory, history).await;
    }
}

#[cfg(feature = "sqlite-system")]
async fn verify_sources(mode: HistoryGenerationMode, search_memory: bool, search_history: bool) {
    use neuromita::{
        api::CharacterApi,
        memory::{MemoryCommand, MemoryId, MemoryPriority, MemoryRecord},
    };
    let _lock = ONE_APP.lock().await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let app = ApplicationLifecycle::start(config(tx)).await.unwrap();
    let memory = MemoryRecord::fact(
        MemoryId::new(),
        MemoryPriority::High,
        "Orchid flower is growing near the window",
    );
    let id = memory.id;
    let owner = CharacterApi::get(CharacterId::Crazy).unwrap();
    owner
        .edit_memories(
            owner.memories().await.unwrap(),
            vec![MemoryCommand::ImportRecord { record: memory }],
        )
        .await
        .unwrap();
    let archived = ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("Orchid flower has bloomed yesterday".into()).unwrap(),
    )
    .unwrap();
    ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("Today we travel".into()).unwrap(),
    )
    .unwrap();
    let settings = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
    SettingsApi::replace(
        settings.revision,
        HistoryGenerationSettings {
            mode,
            search_memory,
            search_history,
            use_rrf: !mode.keyword(),
            method_weights: neuromita::retrieval_contract::RankWeights {
                keyword: 50,
                fts: 175,
                vector: 100,
            },
            max_results: 2,
            active_messages: 1,
            ..settings.value
        },
    )
    .unwrap();
    let request = ChatApi::initiate(InitiateRequest::new(
        CharacterId::Crazy,
        "Orchid",
        RequestSource::Presenter,
    ))
    .unwrap();
    let call = next_call(&mut calls).await;
    let evidence = call.input.prepared_knowledge.as_deref().unwrap_or("");
    assert_eq!(
        evidence.contains(&id.0.to_string()),
        search_memory,
        "{evidence}"
    );
    assert_eq!(
        evidence.contains(&archived.0.to_string()),
        search_history,
        "{evidence}"
    );
    call.reply.send("Found both".into()).unwrap();
    let done = timeout(Duration::from_secs(5), request.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        done.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    use neuromita::knowledge::history_selection::{Decision, HistoryRoute, Selection};
    let scope =
        neuromita::request::DiagnosticScope::owner(CharacterId::Crazy, RequestSource::Presenter);
    let diagnostics = ChatApi::diagnostics_for(scope).unwrap();
    let record = diagnostics.request(request.id()).unwrap();
    let context = record.trace.view().context.unwrap();
    assert_eq!(context.history_route, Some(HistoryRoute::Joint));
    let trace = context.history_selection.unwrap();
    if search_history {
        assert_eq!(trace.outcome, Selection::Selected);
    }
    assert!(trace.timing.total_us.is_some());
    assert_eq!(
        trace.candidates.len(),
        usize::from(search_memory) + usize::from(search_history)
    );
    for (id, history) in [(archived.0, true), (id.0, false)] {
        if !(if history {
            search_history
        } else {
            search_memory
        }) {
            continue;
        }
        let row = trace.candidates.iter().find(|row| row.id == id).unwrap();
        assert_eq!(row.history, history);
        assert!(row.fts.is_some());
        assert_eq!(row.keyword.is_some(), mode.keyword());
        let expected = if mode.keyword() { 2.25 } else { 1.75 / 61.0 };
        assert!((row.initial_score - expected).abs() < 1e-10, "{row:?}");
        assert!(row.vector.is_none());
        assert_eq!(row.decision, Decision::Included);
    }
    assert_eq!(trace.reranked, 0);
    app.shutdown().await.unwrap();
}

#[cfg(feature = "sqlite-system")]
#[tokio::test]
async fn fts_generation_uses_scoped_unicode61_for_memory_and_history_and_excludes_hidden() {
    use neuromita::{
        api::CharacterApi,
        memory::{MemoryCommand, MemoryId, MemoryPriority, MemoryRecord},
    };

    let _lock = ONE_APP.lock().await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let app = ApplicationLifecycle::start(config(tx)).await.unwrap();
    let owner = CharacterApi::get(CharacterId::Crazy).unwrap();
    let active = MemoryRecord::fact(
        MemoryId::new(),
        MemoryPriority::Normal,
        "A quiet café beside the river",
    );
    let mut rag_only = MemoryRecord::fact(
        MemoryId::new(),
        MemoryPriority::Normal,
        "The café serves breakfast at dawn",
    );
    rag_only.kind = neuromita::memory::MemoryKind::RagOnly;
    let rag_only_id = rag_only.id;
    let hidden = MemoryRecord::fact(
        MemoryId::new(),
        MemoryPriority::High,
        "A forgotten café on the hill",
    );
    let unrelated = MemoryRecord::fact(
        MemoryId::new(),
        MemoryPriority::Critical,
        "A mountain without any matching terms",
    );
    let active_id = active.id;
    let hidden_id = hidden.id;
    let unrelated_id = unrelated.id;
    let result = owner
        .edit_memories(
            owner.memories().await.unwrap(),
            vec![
                MemoryCommand::ImportRecord { record: active },
                MemoryCommand::ImportRecord { record: rag_only },
                MemoryCommand::ImportRecord { record: hidden },
                MemoryCommand::ImportRecord { record: unrelated },
            ],
        )
        .await
        .unwrap();
    owner
        .edit_memories(
            result.snapshot,
            vec![MemoryCommand::Forget { id: hidden_id }],
        )
        .await
        .unwrap();
    let other = CharacterApi::get(CharacterId::Kind).unwrap();
    let other_memory = MemoryRecord::fact(
        MemoryId::new(),
        MemoryPriority::Critical,
        "Another character's café",
    );
    let other_id = other_memory.id;
    other
        .edit_memories(
            other.memories().await.unwrap(),
            vec![MemoryCommand::ImportRecord {
                record: other_memory,
            }],
        )
        .await
        .unwrap();
    let archived = ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("The cafe opened yesterday".into()).unwrap(),
    )
    .unwrap();
    ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("A new morning begins".into()).unwrap(),
    )
    .unwrap();

    let settings = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
    SettingsApi::replace(
        settings.revision,
        HistoryGenerationSettings {
            mode: HistoryGenerationMode::Fts,
            max_results: 3,
            active_messages: 1,
            ..settings.value
        },
    )
    .unwrap();
    let request = ChatApi::initiate(InitiateRequest::new(
        CharacterId::Crazy,
        "cafe",
        RequestSource::Presenter,
    ))
    .unwrap();
    let call = next_call(&mut calls).await;
    let evidence = call.input.prepared_knowledge.as_deref().unwrap_or("");
    assert!(evidence.contains(&active_id.0.to_string()), "{evidence}");
    assert!(evidence.contains(&rag_only_id.0.to_string()), "{evidence}");
    assert!(evidence.contains(&archived.0.to_string()), "{evidence}");
    assert!(!evidence.contains(&hidden_id.0.to_string()), "{evidence}");
    assert!(
        !evidence.contains(&unrelated_id.0.to_string()),
        "{evidence}"
    );
    assert!(!evidence.contains(&other_id.0.to_string()), "{evidence}");
    call.reply
        .send("Found archived source evidence".into())
        .unwrap();
    assert!(matches!(
        timeout(Duration::from_secs(5), request.wait())
            .await
            .unwrap()
            .unwrap()
            .state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));

    app.shutdown().await.unwrap();
}

#[tokio::test]
async fn reply_and_react_share_lexical_memory_history_admission_without_cross_character_evidence() {
    use neuromita::{
        api::CharacterApi,
        memory::{MemoryCommand, MemoryId, MemoryPriority, MemoryRecord},
        request::ReactRequest,
    };

    let _lock = ONE_APP.lock().await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let app = ApplicationLifecycle::start(config(tx)).await.unwrap();
    let owner = CharacterApi::get(CharacterId::Crazy).unwrap();
    let memory = MemoryRecord::fact(
        MemoryId::new(),
        MemoryPriority::High,
        "Pear orchard belongs to Crazy",
    );
    let memory_id = memory.id;
    owner
        .edit_memories(
            owner.memories().await.unwrap(),
            vec![MemoryCommand::ImportRecord { record: memory }],
        )
        .await
        .unwrap();
    let archived = ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("Pear orchard grew in spring".into()).unwrap(),
    )
    .unwrap();
    let target = ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("What happened to the orchard?".into()).unwrap(),
    )
    .unwrap();
    let settings = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
    SettingsApi::replace(
        settings.revision,
        HistoryGenerationSettings {
            mode: HistoryGenerationMode::Keyword,
            max_results: 2,
            active_messages: 1,
            ..settings.value
        },
    )
    .unwrap();

    let reply = ChatApi::reply(ReplyRequest::new(
        CharacterId::Crazy,
        target,
        RequestSource::Presenter,
    ))
    .unwrap();
    let call = next_call(&mut calls).await;
    let evidence = call.input.prepared_knowledge.as_deref().unwrap_or("");
    assert!(evidence.contains(&memory_id.0.to_string()), "{evidence}");
    assert!(evidence.contains(&archived.0.to_string()), "{evidence}");
    assert!(!evidence.contains(&target.0.to_string()), "{evidence}");
    call.reply.send("Remembered".into()).unwrap();
    assert!(matches!(
        timeout(Duration::from_secs(5), reply.wait())
            .await
            .unwrap()
            .unwrap()
            .state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));

    let react = ChatApi::react(ReactRequest::new(
        CharacterId::Crazy,
        target,
        Arc::clone(
            UserInput::new("Remember the pear orchard".into())
                .unwrap()
                .text(),
        ),
        RequestSource::Presenter,
    ))
    .unwrap();
    let call = next_call(&mut calls).await;
    let evidence = call.input.prepared_knowledge.as_deref().unwrap_or("");
    assert!(evidence.contains(&memory_id.0.to_string()), "{evidence}");
    assert!(evidence.contains(&archived.0.to_string()), "{evidence}");
    assert!(!evidence.contains(&target.0.to_string()), "{evidence}");
    call.reply.send("Acknowledged".into()).unwrap();
    assert!(matches!(
        timeout(Duration::from_secs(5), react.wait())
            .await
            .unwrap()
            .unwrap()
            .state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    app.shutdown().await.unwrap();
}

struct JointEmbedding {
    space: neuromita::knowledge::embedding::EmbeddingSpace,
    queries: std::sync::atomic::AtomicUsize,
    documents: std::sync::atomic::AtomicUsize,
}

impl JointEmbedding {
    fn new() -> Self {
        Self {
            space: neuromita::knowledge::embedding::EmbeddingSpace::new(
                "fixture",
                "joint-generation",
                "v1",
                2,
            )
            .unwrap(),
            queries: std::sync::atomic::AtomicUsize::new(0),
            documents: std::sync::atomic::AtomicUsize::new(0),
        }
    }
}

impl neuromita::knowledge::embedding::EmbeddingProvider for JointEmbedding {
    fn space(&self) -> &neuromita::knowledge::embedding::EmbeddingSpace {
        &self.space
    }

    fn embed(
        &self,
        purpose: neuromita::knowledge::embedding::EmbeddingPurpose,
        _: String,
    ) -> neuromita::knowledge::embedding::EmbeddingFuture<
        '_,
        neuromita::knowledge::embedding::Embedding,
    > {
        Box::pin(async move {
            if purpose == neuromita::knowledge::embedding::EmbeddingPurpose::Query {
                self.queries
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            neuromita::knowledge::embedding::Embedding::new(vec![1.0, 0.0], &self.space)
        })
    }

    fn embed_documents(
        &self,
        texts: Vec<String>,
    ) -> neuromita::knowledge::embedding::EmbeddingFuture<
        '_,
        Vec<neuromita::knowledge::embedding::Embedding>,
    > {
        Box::pin(async move {
            self.documents
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            texts
                .into_iter()
                .map(|_| {
                    neuromita::knowledge::embedding::Embedding::new(vec![1.0, 0.0], &self.space)
                })
                .collect()
        })
    }
}

struct JointReranker {
    calls: std::sync::atomic::AtomicUsize,
    candidate_count: std::sync::atomic::AtomicUsize,
    failure: bool,
}

impl neuromita::knowledge::reranking::RerankProvider for JointReranker {
    fn score<'a>(
        &'a self,
        _: &'a str,
        texts: &'a [String],
    ) -> neuromita::knowledge::reranking::RerankFuture<'a> {
        Box::pin(async move {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.candidate_count
                .store(texts.len(), std::sync::atomic::Ordering::SeqCst);
            if self.failure {
                return Err(neuromita::knowledge::embedding::EmbeddingError::Transport(
                    "joint reranker offline".into(),
                ));
            }
            Ok(texts
                .iter()
                .map(|text| if text.contains("Gallery") { 0.99 } else { 0.1 })
                .collect())
        })
    }
}

#[tokio::test]
async fn both_sources_disabled_skip_vector_models_and_keep_the_active_window() {
    let _lock = ONE_APP.lock().await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let app = ApplicationLifecycle::start(config(tx)).await.unwrap();
    let settings = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
    SettingsApi::replace(
        settings.revision,
        HistoryGenerationSettings {
            mode: HistoryGenerationMode::VectorKeywordFts,
            active_messages: 1,
            search_history: false,
            search_memory: false,
            ..settings.value
        },
    )
    .unwrap();
    let publish = |text: &str| {
        ChatApi::publish_message(CharacterId::Crazy, UserInput::new(text.into()).unwrap()).unwrap()
    };
    let old = publish("Archived only");
    let focus = publish("Current turn");
    let request = ChatApi::reply(ReplyRequest::new(
        CharacterId::Crazy,
        focus,
        RequestSource::Presenter,
    ))
    .unwrap();
    let call = next_call(&mut calls).await;
    let window = call.input.history_window.as_ref().unwrap();
    assert!(!window.is_active(old));
    assert!(window.is_active(focus));
    assert_eq!(window.archived_count(), 0);
    call.reply.send("Confirmed".into()).unwrap();
    let done = timeout(Duration::from_secs(5), request.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        done.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    assert_eq!(
        SettingsApi::snapshot::<HistoryGenerationSettings>()
            .unwrap()
            .value
            .mode,
        HistoryGenerationMode::VectorKeywordFts
    );
    app.shutdown().await.unwrap();
}

#[tokio::test]
async fn disabled_history_does_not_block_vector_generation_when_memory_search_is_enabled() {
    use neuromita::{
        api::CharacterApi,
        memory::{MemoryCommand, MemoryId, MemoryPriority, MemoryRecord},
    };

    let _lock = ONE_APP.lock().await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let app = ApplicationLifecycle::start(config(tx)).await.unwrap();
    let owner = CharacterApi::get(CharacterId::Crazy).unwrap();
    let memory = MemoryRecord::fact(MemoryId::new(), MemoryPriority::High, "Orchid on the shelf");
    owner
        .edit_memories(
            owner.memories().await.unwrap(),
            vec![MemoryCommand::ImportRecord { record: memory }],
        )
        .await
        .unwrap();
    let archived = ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("Orchid in the archive".into()).unwrap(),
    )
    .unwrap();
    let focus =
        ChatApi::publish_message(CharacterId::Crazy, UserInput::new("Orchid".into()).unwrap())
            .unwrap();
    let settings = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
    SettingsApi::replace(
        settings.revision,
        HistoryGenerationSettings {
            mode: HistoryGenerationMode::Vector,
            active_messages: 1,
            search_history: false,
            search_memory: true,
            ..settings.value
        },
    )
    .unwrap();
    let request = ChatApi::reply(ReplyRequest::new(
        CharacterId::Crazy,
        focus,
        RequestSource::Presenter,
    ))
    .unwrap();
    let call = next_call(&mut calls).await;
    let evidence = call.input.prepared_knowledge.clone().unwrap_or_default();
    call.reply.send("Confirmed".into()).unwrap();
    let done = timeout(Duration::from_secs(5), request.wait())
        .await
        .unwrap()
        .unwrap();
    app.shutdown().await.unwrap();
    assert!(matches!(
        done.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    assert!(evidence.contains("Orchid on the shelf"), "{evidence}");
    assert!(!evidence.contains("Orchid in the archive"), "{evidence}");
    assert!(!evidence.contains(&archived.0.to_string()), "{evidence}");
}

#[tokio::test]
async fn history_off_preserves_local_facts_without_using_the_embedding_provider() {
    use neuromita::{
        api::CharacterApi,
        knowledge::semantic_memory::SemanticMemoryRetriever,
        memory::{MemoryCommand, MemoryId, MemoryPriority, MemoryRecord},
    };
    use std::sync::atomic::Ordering;

    let _lock = ONE_APP.lock().await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let mut application = config(tx);
    let embedding = Arc::new(JointEmbedding::new());
    application.knowledge = KnowledgeRetrieval::semantic(Arc::new(
        SemanticMemoryRetriever::new(embedding.clone(), 64).unwrap(),
    ));
    let app = ApplicationLifecycle::start(application).await.unwrap();
    let owner = CharacterApi::get(CharacterId::Crazy).unwrap();
    let record = MemoryRecord::fact(MemoryId::new(), MemoryPriority::High, "Orchid on the shelf");
    owner
        .edit_memories(
            owner.memories().await.unwrap(),
            vec![MemoryCommand::ImportRecord { record }],
        )
        .await
        .unwrap();
    assert_eq!(
        SettingsApi::snapshot::<HistoryGenerationSettings>()
            .unwrap()
            .value
            .mode,
        HistoryGenerationMode::Off
    );
    let focus =
        ChatApi::publish_message(CharacterId::Crazy, UserInput::new("Orchid".into()).unwrap())
            .unwrap();
    let request = ChatApi::reply(ReplyRequest::new(
        CharacterId::Crazy,
        focus,
        RequestSource::Presenter,
    ))
    .unwrap();
    let call = next_call(&mut calls).await;
    let evidence = call.input.prepared_knowledge.unwrap_or_default();
    call.reply.send("Confirmed".into()).unwrap();
    let done = timeout(Duration::from_secs(5), request.wait())
        .await
        .unwrap()
        .unwrap();
    app.shutdown().await.unwrap();
    assert!(matches!(
        done.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    assert_eq!(embedding.queries.load(Ordering::SeqCst), 0);
    assert_eq!(embedding.documents.load(Ordering::SeqCst), 0);
    assert!(evidence.contains("Orchid on the shelf"), "{evidence}");
}

#[tokio::test]
async fn separate_vector_memory_and_keyword_history_do_not_claim_a_joint_ranking() {
    use neuromita::{
        api::CharacterApi,
        knowledge::{history_selection::HistoryRoute, semantic_memory::SemanticMemoryRetriever},
        memory::{MemoryCommand, MemoryId, MemoryPriority, MemoryRecord},
    };
    let _lock = ONE_APP.lock().await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let mut application = config(tx);
    let embedding = Arc::new(JointEmbedding::new());
    application.knowledge = KnowledgeRetrieval::semantic(Arc::new(
        SemanticMemoryRetriever::new(embedding.clone(), 64).unwrap(),
    ));
    let app = ApplicationLifecycle::start(application).await.unwrap();
    let owner = CharacterApi::get(CharacterId::Crazy).unwrap();
    let record = MemoryRecord::fact(MemoryId::new(), MemoryPriority::High, "Orchid on the shelf");
    owner
        .edit_memories(
            owner.memories().await.unwrap(),
            vec![MemoryCommand::ImportRecord { record }],
        )
        .await
        .unwrap();
    let archived = ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("Orchid in the garden".into()).unwrap(),
    )
    .unwrap();
    let focus =
        ChatApi::publish_message(CharacterId::Crazy, UserInput::new("Orchid".into()).unwrap())
            .unwrap();
    let settings = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
    SettingsApi::replace(
        settings.revision,
        HistoryGenerationSettings {
            mode: HistoryGenerationMode::Keyword,
            active_messages: 1,
            ..settings.value
        },
    )
    .unwrap();
    let request = ChatApi::reply(ReplyRequest::new(
        CharacterId::Crazy,
        focus,
        RequestSource::Presenter,
    ))
    .unwrap();
    let call = next_call(&mut calls).await;
    let evidence = call.input.prepared_knowledge.clone().unwrap_or_default();
    call.reply.send("Confirmed".into()).unwrap();
    let done = timeout(Duration::from_secs(5), request.wait())
        .await
        .unwrap()
        .unwrap();
    let scope =
        neuromita::request::DiagnosticScope::owner(CharacterId::Crazy, RequestSource::Presenter);
    let record = ChatApi::diagnostics_for(scope)
        .unwrap()
        .request(request.id())
        .unwrap();
    let context = record.trace.view().context.unwrap();
    app.shutdown().await.unwrap();
    assert!(matches!(
        done.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    assert!(evidence.contains("Orchid on the shelf"), "{evidence}");
    assert!(evidence.contains(&archived.0.to_string()), "{evidence}");
    assert_eq!(
        embedding.queries.load(std::sync::atomic::Ordering::SeqCst),
        1
    );
    assert_eq!(context.history_route, Some(HistoryRoute::Separate));
    let history = context.history_selection.unwrap();
    assert!(history.query_budget.is_some());
    assert!(history.timing.total_us.is_some());
    assert!(history.candidates.iter().all(|hit| hit.history));
    assert!(history.candidates.iter().any(|hit| hit.id == archived.0
        && hit.decision == neuromita::knowledge::history_selection::Decision::Included));
}

#[tokio::test]
async fn joint_vector_generation_uses_one_embedding_query_and_one_cross_source_rerank() {
    check_vector_reranking(true).await;
}

#[tokio::test]
async fn joint_vector_generation_can_skip_the_configured_reranker() {
    check_vector_reranking(false).await;
}

async fn check_vector_reranking(use_reranker: bool) {
    use neuromita::{
        api::CharacterApi,
        knowledge::{reranking::RerankPolicy, semantic_memory::SemanticMemoryRetriever},
        memory::{MemoryCommand, MemoryId, MemoryPriority, MemoryRecord},
    };
    use std::sync::atomic::Ordering;
    let _lock = ONE_APP.lock().await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let embedding = Arc::new(JointEmbedding::new());
    let rerank = Arc::new(JointReranker {
        calls: std::sync::atomic::AtomicUsize::new(0),
        candidate_count: std::sync::atomic::AtomicUsize::new(0),
        failure: false,
    });
    let mut application = config(tx);
    application.knowledge = KnowledgeRetrieval::semantic(Arc::new(
        SemanticMemoryRetriever::new(embedding.clone(), 64)
            .unwrap()
            .with_reranker(
                rerank.clone(),
                RerankPolicy {
                    alpha: 1.0,
                    limit: 4,
                },
            )
            .unwrap(),
    ));
    let app = ApplicationLifecycle::start(application).await.unwrap();
    let owner = CharacterApi::get(CharacterId::Crazy).unwrap();
    let memory = MemoryRecord::fact(
        MemoryId::new(),
        MemoryPriority::Critical,
        "Orchid belongs to memory",
    );
    let memory_id = memory.id;
    owner
        .edit_memories(
            owner.memories().await.unwrap(),
            vec![MemoryCommand::ImportRecord { record: memory }],
        )
        .await
        .unwrap();
    let archived = ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("Gallery contains the archived orchid photograph".into()).unwrap(),
    )
    .unwrap();
    let active = ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("This is the current unrelated message".into()).unwrap(),
    )
    .unwrap();
    let settings = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
    SettingsApi::replace(
        settings.revision,
        HistoryGenerationSettings {
            mode: HistoryGenerationMode::Vector,
            use_reranker,
            max_results: 2,
            active_messages: 1,
            ..settings.value
        },
    )
    .unwrap();
    let request = ChatApi::reply(ReplyRequest::new(
        CharacterId::Crazy,
        active,
        RequestSource::Presenter,
    ))
    .unwrap();
    let call = tokio::select! {
        call = next_call(&mut calls) => call,
        outcome = request.wait() => panic!("joint retrieval finished before reaching the provider: {outcome:?}"),
    };
    let evidence = call.input.prepared_knowledge.as_deref().unwrap_or("");
    assert!(evidence.contains(&memory_id.0.to_string()), "{evidence}");
    assert!(evidence.contains(&archived.0.to_string()), "{evidence}");
    assert!(!evidence.contains(&active.0.to_string()), "{evidence}");
    assert_eq!(embedding.queries.load(Ordering::SeqCst), 1);
    assert_eq!(embedding.documents.load(Ordering::SeqCst), 1);
    assert_eq!(
        rerank.calls.load(Ordering::SeqCst),
        usize::from(use_reranker)
    );
    assert_eq!(
        rerank.candidate_count.load(Ordering::SeqCst),
        if use_reranker { 2 } else { 0 }
    );
    call.reply.send("Both".into()).unwrap();
    assert!(matches!(
        timeout(Duration::from_secs(5), request.wait())
            .await
            .unwrap()
            .unwrap()
            .state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    use neuromita::knowledge::history_selection::{Decision, HistoryRoute, Selection};
    let scope =
        neuromita::request::DiagnosticScope::owner(CharacterId::Crazy, RequestSource::Presenter);
    let diagnostics = ChatApi::diagnostics_for(scope).unwrap();
    let record = diagnostics.request(request.id()).unwrap();
    let context = record.trace.view().context.unwrap();
    assert_eq!(context.history_route, Some(HistoryRoute::Joint));
    let trace = context.history_selection.unwrap();
    assert_eq!(trace.outcome, Selection::Selected);
    assert!(trace.timing.total_us.is_some());
    assert_eq!(trace.candidates.len(), 2);
    for (id, history) in [(archived.0, true), (memory_id.0, false)] {
        let row = trace.candidates.iter().find(|row| row.id == id).unwrap();
        assert_eq!(row.history, history);
        assert_eq!(row.decision, Decision::Included);
    }
    assert_eq!(trace.reranked, if use_reranker { 2 } else { 0 });
    assert!(trace.native_vectors);
    assert_eq!(trace.timing.rerank_us.is_some(), use_reranker);
    assert!(trace.timing.query_us.is_some());
    assert!(trace.timing.documents_us.is_some());
    assert!(trace.timing.model_wait_us.is_none());
    app.shutdown().await.unwrap();
}

#[tokio::test]
async fn joint_fusion_one_budget_reranker_selects_history_over_memory_and_rejects_failed_provider()
{
    use neuromita::{
        api::CharacterApi,
        knowledge::{
            reranking::RerankPolicy, retrieval_fusion::FusionMode,
            semantic_memory::SemanticMemoryRetriever,
        },
        memory::{MemoryCommand, MemoryId, MemoryPriority, MemoryRecord},
    };
    use std::sync::atomic::Ordering;
    let _lock = ONE_APP.lock().await;
    for fail in [false, true] {
        let (tx, mut calls) = mpsc::unbounded_channel();
        let embedding = Arc::new(JointEmbedding::new());
        let rerank = Arc::new(JointReranker {
            calls: std::sync::atomic::AtomicUsize::new(0),
            candidate_count: std::sync::atomic::AtomicUsize::new(0),
            failure: fail,
        });
        let mut application = config(tx);
        application.knowledge = KnowledgeRetrieval::semantic_fusion(
            Arc::new(
                SemanticMemoryRetriever::new(embedding.clone(), 64)
                    .unwrap()
                    .with_reranker(
                        rerank.clone(),
                        RerankPolicy {
                            alpha: 1.0,
                            limit: 4,
                        },
                    )
                    .unwrap(),
            ),
            FusionMode::Union,
        )
        .unwrap();
        let app = ApplicationLifecycle::start(application).await.unwrap();
        let owner = CharacterApi::get(CharacterId::Crazy).unwrap();
        let memory = MemoryRecord::fact(
            MemoryId::new(),
            MemoryPriority::Critical,
            "Orchid belongs to memory",
        );
        let memory_id = memory.id;
        owner
            .edit_memories(
                owner.memories().await.unwrap(),
                vec![MemoryCommand::ImportRecord { record: memory }],
            )
            .await
            .unwrap();
        let archived = ChatApi::publish_message(
            CharacterId::Crazy,
            UserInput::new("Gallery contains the archived orchid photograph".into()).unwrap(),
        )
        .unwrap();
        ChatApi::publish_message(
            CharacterId::Crazy,
            UserInput::new("An unrelated active message".into()).unwrap(),
        )
        .unwrap();
        let settings = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
        SettingsApi::replace(
            settings.revision,
            HistoryGenerationSettings {
                mode: HistoryGenerationMode::Fusion,
                max_results: 1,
                active_messages: 1,
                ..settings.value
            },
        )
        .unwrap();
        let request = ChatApi::initiate(InitiateRequest::new(
            CharacterId::Crazy,
            "Orchid",
            RequestSource::Presenter,
        ))
        .unwrap();
        if fail {
            let done = timeout(Duration::from_secs(5), request.wait())
                .await
                .unwrap()
                .unwrap();
            assert!(
                matches!(
                    done.state,
                    RequestState::Finished(RequestOutcome::TextGenerationFailed(_))
                ),
                "{:?}",
                done.state
            );
            assert!(
                calls.try_recv().is_err(),
                "failed reranker leaked an LLM request"
            );
        } else {
            let call = next_call(&mut calls).await;
            let evidence = call.input.prepared_knowledge.as_deref().unwrap_or("");
            assert!(evidence.contains(&archived.0.to_string()), "{evidence}");
            assert!(!evidence.contains(&memory_id.0.to_string()), "{evidence}");
            assert_eq!(evidence.matches("[RETRIEVED TIMELINE EVIDENCE]").count(), 1);
            call.reply.send("Chosen".into()).unwrap();
            assert!(matches!(
                timeout(Duration::from_secs(5), request.wait())
                    .await
                    .unwrap()
                    .unwrap()
                    .state,
                RequestState::Finished(RequestOutcome::Success(_))
            ));
        }
        use neuromita::knowledge::history_selection::{Decision, HistoryRoute};
        let scope = neuromita::request::DiagnosticScope::owner(
            CharacterId::Crazy,
            RequestSource::Presenter,
        );
        let diagnostics = ChatApi::diagnostics_for(scope).unwrap();
        let record = diagnostics.request(request.id()).unwrap();
        let context = record.trace.view().context.unwrap();
        assert_eq!(context.history_route, Some(HistoryRoute::Joint));
        if fail {
            assert!(context.history_selection.is_none());
        } else {
            let trace = context.history_selection.unwrap();
            assert_eq!(trace.candidates.len(), 2);
            let chosen = &trace.candidates[0];
            let rejected = &trace.candidates[1];
            assert_eq!(
                (chosen.id, chosen.decision),
                (archived.0, Decision::Included)
            );
            assert_eq!(
                (rejected.id, rejected.decision),
                (memory_id.0, Decision::Limit)
            );
        }
        assert_eq!(embedding.queries.load(Ordering::SeqCst), 1);
        assert_eq!(rerank.calls.load(Ordering::SeqCst), 1);
        app.shutdown().await.unwrap();
    }
}

struct PausedJointReranker {
    started: Arc<tokio::sync::Notify>,
    resume: Arc<tokio::sync::Notify>,
}

impl neuromita::knowledge::reranking::RerankProvider for PausedJointReranker {
    fn score<'a>(
        &'a self,
        _: &'a str,
        texts: &'a [String],
    ) -> neuromita::knowledge::reranking::RerankFuture<'a> {
        Box::pin(async move {
            self.started.notify_one();
            self.resume.notified().await;
            Ok(vec![0.5; texts.len()])
        })
    }
}

#[tokio::test]
async fn timeline_revision_change_during_joint_rerank_cancels_before_llm_admission() {
    use neuromita::{
        api::CharacterApi,
        knowledge::{reranking::RerankPolicy, semantic_memory::SemanticMemoryRetriever},
        memory::{MemoryCommand, MemoryId, MemoryPriority, MemoryRecord},
    };

    let _lock = ONE_APP.lock().await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let reranker = Arc::new(PausedJointReranker {
        started: Arc::new(tokio::sync::Notify::new()),
        resume: Arc::new(tokio::sync::Notify::new()),
    });
    let mut application = config(tx);
    application.knowledge = KnowledgeRetrieval::semantic(Arc::new(
        SemanticMemoryRetriever::new(Arc::new(JointEmbedding::new()), 64)
            .unwrap()
            .with_reranker(
                reranker.clone(),
                RerankPolicy {
                    alpha: 0.5,
                    limit: 3,
                },
            )
            .unwrap(),
    ));
    let app = ApplicationLifecycle::start(application).await.unwrap();
    let owner = CharacterApi::get(CharacterId::Crazy).unwrap();
    owner
        .edit_memories(
            owner.memories().await.unwrap(),
            vec![MemoryCommand::ImportRecord {
                record: MemoryRecord::fact(MemoryId::new(), MemoryPriority::High, "Orchid memory"),
            }],
        )
        .await
        .unwrap();
    ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("Gallery archived orchid".into()).unwrap(),
    )
    .unwrap();
    ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("Active topic".into()).unwrap(),
    )
    .unwrap();
    let settings = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
    SettingsApi::replace(
        settings.revision,
        HistoryGenerationSettings {
            mode: HistoryGenerationMode::Vector,
            active_messages: 1,
            ..settings.value
        },
    )
    .unwrap();
    let request = ChatApi::initiate(InitiateRequest::new(
        CharacterId::Crazy,
        "Orchid",
        RequestSource::Presenter,
    ))
    .unwrap();
    timeout(Duration::from_secs(5), reranker.started.notified())
        .await
        .unwrap();
    ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("Timeline changed during joint reranking".into()).unwrap(),
    )
    .unwrap();
    reranker.resume.notify_one();
    let done = timeout(Duration::from_secs(5), request.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(
        !matches!(
            done.state,
            RequestState::Finished(RequestOutcome::Success(_))
        ),
        "{:?}",
        done.state
    );
    assert!(
        calls.try_recv().is_err(),
        "stale History/Memory selection leaked to LLM"
    );
    app.shutdown().await.unwrap();
}

#[tokio::test]
async fn joint_generation_retains_memory_intersection_policy_without_suppressing_history() {
    use neuromita::{
        api::CharacterApi,
        knowledge::{retrieval_fusion::FusionMode, semantic_memory::SemanticMemoryRetriever},
        memory::{MemoryCommand, MemoryId, MemoryPriority, MemoryRecord},
    };
    let _lock = ONE_APP.lock().await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let mut application = config(tx);
    application.knowledge = KnowledgeRetrieval::semantic_fusion(
        Arc::new(SemanticMemoryRetriever::new(Arc::new(JointEmbedding::new()), 32).unwrap()),
        FusionMode::Intersect {
            min_methods: 2,
            require_vector: true,
        },
    )
    .unwrap();
    let app = ApplicationLifecycle::start(application).await.unwrap();
    let owner = CharacterApi::get(CharacterId::Crazy).unwrap();
    let memory = MemoryRecord::fact(
        MemoryId::new(),
        MemoryPriority::Critical,
        "Unrelated orchard memory",
    );
    let ignored_id = memory.id;
    owner
        .edit_memories(
            owner.memories().await.unwrap(),
            vec![MemoryCommand::ImportRecord { record: memory }],
        )
        .await
        .unwrap();
    let archived = ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("Gallery has the antique orchid".into()).unwrap(),
    )
    .unwrap();
    ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("Active topic".into()).unwrap(),
    )
    .unwrap();
    let settings = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
    SettingsApi::replace(
        settings.revision,
        HistoryGenerationSettings {
            mode: HistoryGenerationMode::Vector,
            max_results: 1,
            active_messages: 1,
            ..settings.value
        },
    )
    .unwrap();
    let request = ChatApi::initiate(InitiateRequest::new(
        CharacterId::Crazy,
        "Orchid",
        RequestSource::Presenter,
    ))
    .unwrap();
    let call = next_call(&mut calls).await;
    let evidence = call.input.prepared_knowledge.as_deref().unwrap_or("");
    assert!(evidence.contains(&archived.0.to_string()), "{evidence}");
    assert!(!evidence.contains(&ignored_id.0.to_string()), "{evidence}");
    call.reply.send("Selected".into()).unwrap();
    assert!(matches!(
        timeout(Duration::from_secs(5), request.wait())
            .await
            .unwrap()
            .unwrap()
            .state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    app.shutdown().await.unwrap();
}

#[tokio::test]
async fn joint_semantic_react_uses_one_scoped_memory_history_selection() {
    use neuromita::{
        api::CharacterApi,
        knowledge::{reranking::RerankPolicy, semantic_memory::SemanticMemoryRetriever},
        memory::{MemoryCommand, MemoryId, MemoryPriority, MemoryRecord},
        request::ReactRequest,
    };
    use std::sync::atomic::Ordering;

    let _lock = ONE_APP.lock().await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let embedding = Arc::new(JointEmbedding::new());
    let reranker = Arc::new(JointReranker {
        calls: std::sync::atomic::AtomicUsize::new(0),
        candidate_count: std::sync::atomic::AtomicUsize::new(0),
        failure: false,
    });
    let mut application = config(tx);
    application.knowledge = KnowledgeRetrieval::semantic(Arc::new(
        SemanticMemoryRetriever::new(embedding.clone(), 64)
            .unwrap()
            .with_reranker(
                reranker.clone(),
                RerankPolicy {
                    alpha: 0.75,
                    limit: 4,
                },
            )
            .unwrap(),
    ));
    let app = ApplicationLifecycle::start(application).await.unwrap();
    let owner = CharacterApi::get(CharacterId::Crazy).unwrap();
    let memory = MemoryRecord::fact(
        MemoryId::new(),
        MemoryPriority::High,
        "Orchid exhibit is a private memory",
    );
    let memory_id = memory.id;
    owner
        .edit_memories(
            owner.memories().await.unwrap(),
            vec![MemoryCommand::ImportRecord { record: memory }],
        )
        .await
        .unwrap();
    let archived = ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("Gallery contains the original orchid photograph".into()).unwrap(),
    )
    .unwrap();
    let active = ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("React to the orchid photograph".into()).unwrap(),
    )
    .unwrap();
    let previous = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
    SettingsApi::replace(
        previous.revision,
        HistoryGenerationSettings {
            mode: HistoryGenerationMode::Vector,
            max_results: 2,
            active_messages: 1,
            ..previous.value
        },
    )
    .unwrap();
    let request = ChatApi::react(ReactRequest::new(
        CharacterId::Crazy,
        active,
        Arc::clone(
            UserInput::new("Orchid gallery memory".into())
                .unwrap()
                .text(),
        ),
        RequestSource::Presenter,
    ))
    .unwrap();
    let call = next_call(&mut calls).await;
    let evidence = call.input.prepared_knowledge.as_deref().unwrap_or("");
    assert!(evidence.contains(&memory_id.0.to_string()), "{evidence}");
    assert!(evidence.contains(&archived.0.to_string()), "{evidence}");
    assert!(!evidence.contains(&active.0.to_string()), "{evidence}");
    assert_eq!(embedding.queries.load(Ordering::SeqCst), 1);
    assert_eq!(embedding.documents.load(Ordering::SeqCst), 1);
    assert_eq!(reranker.calls.load(Ordering::SeqCst), 1);
    assert_eq!(reranker.candidate_count.load(Ordering::SeqCst), 2);
    call.reply.send("Acknowledged".into()).unwrap();
    assert!(matches!(
        timeout(Duration::from_secs(5), request.wait())
            .await
            .unwrap()
            .unwrap()
            .state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    app.shutdown().await.unwrap();
}

struct InvalidScoreReranker(Vec<f64>);

impl neuromita::knowledge::reranking::RerankProvider for InvalidScoreReranker {
    fn score<'a>(
        &'a self,
        _: &'a str,
        _: &'a [String],
    ) -> neuromita::knowledge::reranking::RerankFuture<'a> {
        Box::pin(async move { Ok(self.0.clone()) })
    }
}

#[tokio::test]
async fn joint_generation_rejects_nonfinite_out_of_range_and_unaligned_reranker_scores() {
    use neuromita::knowledge::{reranking::RerankPolicy, semantic_memory::SemanticMemoryRetriever};

    let _lock = ONE_APP.lock().await;
    for scores in [
        vec![],
        vec![f64::NAN],
        vec![f64::INFINITY],
        vec![-0.1],
        vec![1.1],
    ] {
        let (tx, mut calls) = mpsc::unbounded_channel();
        let mut application = config(tx);
        application.knowledge = KnowledgeRetrieval::semantic(Arc::new(
            SemanticMemoryRetriever::new(Arc::new(JointEmbedding::new()), 32)
                .unwrap()
                .with_reranker(
                    Arc::new(InvalidScoreReranker(scores)),
                    RerankPolicy {
                        alpha: 1.0,
                        limit: 4,
                    },
                )
                .unwrap(),
        ));
        let app = ApplicationLifecycle::start(application).await.unwrap();
        ChatApi::publish_message(
            CharacterId::Crazy,
            UserInput::new("Archived orchid gallery".into()).unwrap(),
        )
        .unwrap();
        ChatApi::publish_message(
            CharacterId::Crazy,
            UserInput::new("Active message".into()).unwrap(),
        )
        .unwrap();
        let previous = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
        SettingsApi::replace(
            previous.revision,
            HistoryGenerationSettings {
                mode: HistoryGenerationMode::Vector,
                active_messages: 1,
                ..previous.value
            },
        )
        .unwrap();
        let request = ChatApi::initiate(InitiateRequest::new(
            CharacterId::Crazy,
            "Orchid",
            RequestSource::Presenter,
        ))
        .unwrap();
        let done = timeout(Duration::from_secs(5), request.wait())
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(
                done.state,
                RequestState::Finished(RequestOutcome::TextGenerationFailed(_))
            ),
            "{:?}",
            done.state
        );
        assert!(
            calls.try_recv().is_err(),
            "malformed reranker score leaked to LLM"
        );
        app.shutdown().await.unwrap();
    }
}

#[derive(Clone, Copy)]
enum InvalidEmbeddingCase {
    QueryNonfinite,
    QueryWrongSpace,
    DocumentNonfinite,
    DocumentWrongSpace,
    DocumentCountMismatch,
}

struct InvalidJointEmbedding {
    space: neuromita::knowledge::embedding::EmbeddingSpace,
    case: InvalidEmbeddingCase,
}

impl InvalidJointEmbedding {
    fn new(case: InvalidEmbeddingCase) -> Self {
        Self {
            space: neuromita::knowledge::embedding::EmbeddingSpace::new(
                "fixture",
                "invalid-joint-generation",
                "v1",
                2,
            )
            .unwrap(),
            case,
        }
    }
}

impl neuromita::knowledge::embedding::EmbeddingProvider for InvalidJointEmbedding {
    fn space(&self) -> &neuromita::knowledge::embedding::EmbeddingSpace {
        &self.space
    }

    fn embed(
        &self,
        purpose: neuromita::knowledge::embedding::EmbeddingPurpose,
        _: String,
    ) -> neuromita::knowledge::embedding::EmbeddingFuture<
        '_,
        neuromita::knowledge::embedding::Embedding,
    > {
        use neuromita::knowledge::embedding::{Embedding, EmbeddingPurpose, EmbeddingSpace};
        Box::pin(async move {
            match (purpose, self.case) {
                (EmbeddingPurpose::Query, InvalidEmbeddingCase::QueryNonfinite) => {
                    Embedding::new(vec![1.0, f32::NAN], &self.space)
                }
                (EmbeddingPurpose::Query, InvalidEmbeddingCase::QueryWrongSpace) => {
                    let wrong = EmbeddingSpace::new("fixture", "other-model", "v1", 2)?;
                    Embedding::new(vec![1.0, 0.0], &wrong)
                }
                _ => Embedding::new(vec![1.0, 0.0], &self.space),
            }
        })
    }

    fn embed_documents(
        &self,
        texts: Vec<String>,
    ) -> neuromita::knowledge::embedding::EmbeddingFuture<
        '_,
        Vec<neuromita::knowledge::embedding::Embedding>,
    > {
        use neuromita::knowledge::embedding::{Embedding, EmbeddingSpace};
        Box::pin(async move {
            match self.case {
                InvalidEmbeddingCase::DocumentCountMismatch => Ok(Vec::new()),
                InvalidEmbeddingCase::DocumentNonfinite => {
                    Ok(vec![Embedding::new(vec![f32::INFINITY, 0.0], &self.space)?])
                }
                InvalidEmbeddingCase::DocumentWrongSpace => {
                    let wrong = EmbeddingSpace::new("fixture", "other-model", "v1", 2)?;
                    Ok(vec![Embedding::new(vec![1.0, 0.0], &wrong)?])
                }
                _ => texts
                    .into_iter()
                    .map(|_| Embedding::new(vec![1.0, 0.0], &self.space))
                    .collect(),
            }
        })
    }
}

#[tokio::test]
async fn joint_generation_rejects_malformed_query_and_document_embeddings_before_llm() {
    use neuromita::knowledge::semantic_memory::SemanticMemoryRetriever;

    let _lock = ONE_APP.lock().await;
    for case in [
        InvalidEmbeddingCase::QueryNonfinite,
        InvalidEmbeddingCase::QueryWrongSpace,
        InvalidEmbeddingCase::DocumentNonfinite,
        InvalidEmbeddingCase::DocumentWrongSpace,
        InvalidEmbeddingCase::DocumentCountMismatch,
    ] {
        let (tx, mut calls) = mpsc::unbounded_channel();
        let mut application = config(tx);
        application.knowledge = KnowledgeRetrieval::semantic(Arc::new(
            SemanticMemoryRetriever::new(Arc::new(InvalidJointEmbedding::new(case)), 32).unwrap(),
        ));
        let app = ApplicationLifecycle::start(application).await.unwrap();
        ChatApi::publish_message(
            CharacterId::Crazy,
            UserInput::new("Archived orchid gallery".into()).unwrap(),
        )
        .unwrap();
        ChatApi::publish_message(
            CharacterId::Crazy,
            UserInput::new("Active topic".into()).unwrap(),
        )
        .unwrap();
        let previous = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
        SettingsApi::replace(
            previous.revision,
            HistoryGenerationSettings {
                mode: HistoryGenerationMode::Vector,
                active_messages: 1,
                ..previous.value
            },
        )
        .unwrap();
        let request = ChatApi::initiate(InitiateRequest::new(
            CharacterId::Crazy,
            "Orchid",
            RequestSource::Presenter,
        ))
        .unwrap();
        let done = timeout(Duration::from_secs(5), request.wait())
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(
                done.state,
                RequestState::Finished(RequestOutcome::TextGenerationFailed(_))
            ),
            "{:?}",
            done.state
        );
        assert!(
            calls.try_recv().is_err(),
            "malformed query or document embedding leaked to LLM"
        );
        app.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn timeline_change_during_joint_semantic_react_rerank_cancels_before_llm() {
    use neuromita::{
        knowledge::{reranking::RerankPolicy, semantic_memory::SemanticMemoryRetriever},
        request::ReactRequest,
    };

    let _lock = ONE_APP.lock().await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let reranker = Arc::new(PausedJointReranker {
        started: Arc::new(tokio::sync::Notify::new()),
        resume: Arc::new(tokio::sync::Notify::new()),
    });
    let mut application = config(tx);
    application.knowledge = KnowledgeRetrieval::semantic(Arc::new(
        SemanticMemoryRetriever::new(Arc::new(JointEmbedding::new()), 32)
            .unwrap()
            .with_reranker(
                reranker.clone(),
                RerankPolicy {
                    alpha: 1.0,
                    limit: 4,
                },
            )
            .unwrap(),
    ));
    let app = ApplicationLifecycle::start(application).await.unwrap();
    ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("Gallery orchid archive".into()).unwrap(),
    )
    .unwrap();
    let active = ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("React to this orchid".into()).unwrap(),
    )
    .unwrap();
    let previous = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
    SettingsApi::replace(
        previous.revision,
        HistoryGenerationSettings {
            mode: HistoryGenerationMode::Vector,
            active_messages: 1,
            ..previous.value
        },
    )
    .unwrap();
    let request = ChatApi::react(ReactRequest::new(
        CharacterId::Crazy,
        active,
        Arc::clone(UserInput::new("Gallery".into()).unwrap().text()),
        RequestSource::Presenter,
    ))
    .unwrap();
    timeout(Duration::from_secs(5), reranker.started.notified())
        .await
        .unwrap();
    ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("Timeline advanced during React ranking".into()).unwrap(),
    )
    .unwrap();
    reranker.resume.notify_one();
    let done = timeout(Duration::from_secs(5), request.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(
        !matches!(
            done.state,
            RequestState::Finished(RequestOutcome::Success(_))
        ),
        "{:?}",
        done.state
    );
    assert!(
        calls.try_recv().is_err(),
        "stale React selection leaked to LLM"
    );
    app.shutdown().await.unwrap();
}

#[tokio::test]
async fn keyword_generation_admits_active_fact_and_rag_only_but_not_hidden_or_foreign_sources() {
    use neuromita::{
        api::CharacterApi,
        memory::{MemoryCommand, MemoryId, MemoryKind, MemoryPriority, MemoryRecord},
    };

    let _lock = ONE_APP.lock().await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let app = ApplicationLifecycle::start(config(tx)).await.unwrap();
    let owner = CharacterApi::get(CharacterId::Crazy).unwrap();
    let fact = MemoryRecord::fact(
        MemoryId::new(),
        MemoryPriority::Normal,
        "Saffron garden fact",
    );
    let mut rag_only = MemoryRecord::fact(
        MemoryId::new(),
        MemoryPriority::High,
        "Saffron garden retrieved only",
    );
    rag_only.kind = MemoryKind::RagOnly;
    let forgotten = MemoryRecord::fact(
        MemoryId::new(),
        MemoryPriority::Critical,
        "Saffron hidden garden",
    );
    let (fact_id, rag_only_id, forgotten_id) = (fact.id, rag_only.id, forgotten.id);
    let saved = owner
        .edit_memories(
            owner.memories().await.unwrap(),
            vec![
                MemoryCommand::ImportRecord { record: fact },
                MemoryCommand::ImportRecord { record: rag_only },
                MemoryCommand::ImportRecord { record: forgotten },
            ],
        )
        .await
        .unwrap();
    owner
        .edit_memories(
            saved.snapshot,
            vec![MemoryCommand::Forget { id: forgotten_id }],
        )
        .await
        .unwrap();
    let other = CharacterApi::get(CharacterId::Kind).unwrap();
    let foreign = MemoryRecord::fact(
        MemoryId::new(),
        MemoryPriority::Critical,
        "Saffron foreign garden",
    );
    let foreign_id = foreign.id;
    other
        .edit_memories(
            other.memories().await.unwrap(),
            vec![MemoryCommand::ImportRecord { record: foreign }],
        )
        .await
        .unwrap();
    let archived = ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("Saffron garden was planted last year".into()).unwrap(),
    )
    .unwrap();
    ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("Current unrelated topic".into()).unwrap(),
    )
    .unwrap();

    let off = ChatApi::initiate(InitiateRequest::new(
        CharacterId::Crazy,
        "Saffron",
        RequestSource::Presenter,
    ))
    .unwrap();
    let call = next_call(&mut calls).await;
    let evidence = call.input.prepared_knowledge.as_deref().unwrap_or("");
    assert!(evidence.contains(&fact_id.0.to_string()), "{evidence}");
    assert!(!evidence.contains(&rag_only_id.0.to_string()), "{evidence}");
    assert!(
        !evidence.contains(&forgotten_id.0.to_string()),
        "{evidence}"
    );
    assert!(!evidence.contains(&foreign_id.0.to_string()), "{evidence}");
    assert!(!evidence.contains("[RETRIEVED TIMELINE EVIDENCE]"));
    call.reply.send("Off response".into()).unwrap();
    assert!(matches!(
        timeout(Duration::from_secs(5), off.wait())
            .await
            .unwrap()
            .unwrap()
            .state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));

    let settings = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
    SettingsApi::replace(
        settings.revision,
        HistoryGenerationSettings {
            mode: HistoryGenerationMode::Keyword,
            max_results: 3,
            active_messages: 1,
            ..settings.value
        },
    )
    .unwrap();
    let keyword = ChatApi::initiate(InitiateRequest::new(
        CharacterId::Crazy,
        "Saffron",
        RequestSource::Presenter,
    ))
    .unwrap();
    let call = next_call(&mut calls).await;
    let evidence = call.input.prepared_knowledge.as_deref().unwrap_or("");
    for id in [fact_id.0, rag_only_id.0, archived.0] {
        assert!(
            evidence.contains(&id.to_string()),
            "missing {id}: {evidence}"
        );
    }
    for id in [forgotten_id.0, foreign_id.0] {
        assert!(
            !evidence.contains(&id.to_string()),
            "leaked {id}: {evidence}"
        );
    }
    call.reply.send("Keyword response".into()).unwrap();
    assert!(matches!(
        timeout(Duration::from_secs(5), keyword.wait())
            .await
            .unwrap()
            .unwrap()
            .state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    app.shutdown().await.unwrap();
}

#[tokio::test]
async fn semantic_intersect_admits_rag_only_keyword_match_without_admitting_unmatched_fact() {
    use neuromita::{
        api::CharacterApi,
        knowledge::{retrieval_fusion::FusionMode, semantic_memory::SemanticMemoryRetriever},
        memory::{MemoryCommand, MemoryId, MemoryKind, MemoryPriority, MemoryRecord},
    };

    let _lock = ONE_APP.lock().await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let mut application = config(tx);
    application.knowledge = KnowledgeRetrieval::semantic_fusion(
        Arc::new(SemanticMemoryRetriever::new(Arc::new(JointEmbedding::new()), 32).unwrap()),
        FusionMode::Intersect {
            min_methods: 2,
            require_vector: true,
        },
    )
    .unwrap();
    let app = ApplicationLifecycle::start(application).await.unwrap();
    let owner = CharacterApi::get(CharacterId::Crazy).unwrap();
    let mut rag_only = MemoryRecord::fact(
        MemoryId::new(),
        MemoryPriority::Normal,
        "Copper orchid is in the RagOnly record",
    );
    rag_only.kind = MemoryKind::RagOnly;
    let unmatched = MemoryRecord::fact(
        MemoryId::new(),
        MemoryPriority::Critical,
        "Zebra amethyst waterfall",
    );
    let (rag_only_id, unmatched_id) = (rag_only.id, unmatched.id);
    owner
        .edit_memories(
            owner.memories().await.unwrap(),
            vec![
                MemoryCommand::ImportRecord { record: rag_only },
                MemoryCommand::ImportRecord { record: unmatched },
            ],
        )
        .await
        .unwrap();
    let archived = ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("The copper orchid appeared in older history".into()).unwrap(),
    )
    .unwrap();
    ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("Current topic is elsewhere".into()).unwrap(),
    )
    .unwrap();
    let settings = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
    SettingsApi::replace(
        settings.revision,
        HistoryGenerationSettings {
            mode: HistoryGenerationMode::Vector,
            max_results: 2,
            active_messages: 1,
            ..settings.value
        },
    )
    .unwrap();
    let request = ChatApi::initiate(InitiateRequest::new(
        CharacterId::Crazy,
        "Copper orchid",
        RequestSource::Presenter,
    ))
    .unwrap();
    let call = next_call(&mut calls).await;
    let evidence = call.input.prepared_knowledge.as_deref().unwrap_or("");
    assert!(evidence.contains(&rag_only_id.0.to_string()), "{evidence}");
    assert!(evidence.contains(&archived.0.to_string()), "{evidence}");
    assert!(
        !evidence.contains(&unmatched_id.0.to_string()),
        "{evidence}"
    );
    call.reply.send("Found authorized sources".into()).unwrap();
    assert!(matches!(
        timeout(Duration::from_secs(5), request.wait())
            .await
            .unwrap()
            .unwrap()
            .state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    app.shutdown().await.unwrap();
}

struct TransientEmbeddingTimeout {
    space: neuromita::knowledge::embedding::EmbeddingSpace,
    query_calls: std::sync::atomic::AtomicUsize,
    document_calls: std::sync::atomic::AtomicUsize,
}

impl TransientEmbeddingTimeout {
    fn new() -> Self {
        Self {
            space: neuromita::knowledge::embedding::EmbeddingSpace::new(
                "fixture",
                "transient-timeout",
                "v1",
                2,
            )
            .unwrap(),
            query_calls: std::sync::atomic::AtomicUsize::new(0),
            document_calls: std::sync::atomic::AtomicUsize::new(0),
        }
    }
}

impl neuromita::knowledge::embedding::EmbeddingProvider for TransientEmbeddingTimeout {
    fn space(&self) -> &neuromita::knowledge::embedding::EmbeddingSpace {
        &self.space
    }

    fn embed(
        &self,
        purpose: neuromita::knowledge::embedding::EmbeddingPurpose,
        _: String,
    ) -> neuromita::knowledge::embedding::EmbeddingFuture<
        '_,
        neuromita::knowledge::embedding::Embedding,
    > {
        use neuromita::knowledge::embedding::{Embedding, EmbeddingError, EmbeddingPurpose};
        Box::pin(async move {
            if purpose == EmbeddingPurpose::Query
                && self
                    .query_calls
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                    == 0
            {
                return Err(EmbeddingError::Transport("worker timed out".into()));
            }
            Embedding::new(vec![1.0, 0.0], &self.space)
        })
    }

    fn embed_documents(
        &self,
        texts: Vec<String>,
    ) -> neuromita::knowledge::embedding::EmbeddingFuture<
        '_,
        Vec<neuromita::knowledge::embedding::Embedding>,
    > {
        use neuromita::knowledge::embedding::Embedding;
        Box::pin(async move {
            self.document_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            texts
                .into_iter()
                .map(|_| Embedding::new(vec![1.0, 0.0], &self.space))
                .collect()
        })
    }
}

#[tokio::test]
async fn semantic_generation_transient_embedding_timeout_is_terminal_then_retry_succeeds() {
    use neuromita::knowledge::semantic_memory::SemanticMemoryRetriever;
    use std::sync::atomic::Ordering;

    let _lock = ONE_APP.lock().await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let embedding = Arc::new(TransientEmbeddingTimeout::new());
    let mut application = config(tx);
    application.knowledge = KnowledgeRetrieval::semantic(Arc::new(
        SemanticMemoryRetriever::new(embedding.clone(), 16).unwrap(),
    ));
    let app = ApplicationLifecycle::start(application).await.unwrap();
    let archived = ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("Old orchid archive".into()).unwrap(),
    )
    .unwrap();
    ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("Current conversation tail".into()).unwrap(),
    )
    .unwrap();
    let settings = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
    SettingsApi::replace(
        settings.revision,
        HistoryGenerationSettings {
            mode: HistoryGenerationMode::Vector,
            active_messages: 1,
            ..settings.value
        },
    )
    .unwrap();

    let first = ChatApi::initiate(InitiateRequest::new(
        CharacterId::Crazy,
        "Orchid",
        RequestSource::Presenter,
    ))
    .unwrap();
    let finished = timeout(Duration::from_secs(5), first.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(
            &finished.state,
            RequestState::Finished(RequestOutcome::TextGenerationFailed(error))
                if error.to_string().contains("timed out")
        ),
        "{:?}",
        finished.state
    );
    assert!(
        calls.try_recv().is_err(),
        "failed retrieval invoked the LLM"
    );
    assert_eq!(embedding.query_calls.load(Ordering::SeqCst), 1);
    assert_eq!(embedding.document_calls.load(Ordering::SeqCst), 0);

    let retry = ChatApi::initiate(InitiateRequest::new(
        CharacterId::Crazy,
        "Orchid",
        RequestSource::Presenter,
    ))
    .unwrap();
    let call = next_call(&mut calls).await;
    assert!(
        call.input
            .prepared_knowledge
            .as_deref()
            .unwrap_or("")
            .contains(&archived.0.to_string()),
        "retry did not retrieve the original archived source"
    );
    call.reply.send("Recovered".into()).unwrap();
    let success = timeout(Duration::from_secs(5), retry.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        success.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    assert_eq!(embedding.query_calls.load(Ordering::SeqCst), 2);
    assert_eq!(embedding.document_calls.load(Ordering::SeqCst), 1);
    assert!(calls.try_recv().is_err());
    app.shutdown().await.unwrap();
}

struct PartiallyFailedSourceEmbedding {
    space: neuromita::knowledge::embedding::EmbeddingSpace,
    queries: std::sync::atomic::AtomicUsize,
    documents: std::sync::atomic::AtomicUsize,
    failed_archived: std::sync::atomic::AtomicBool,
}

impl PartiallyFailedSourceEmbedding {
    fn new() -> Self {
        Self {
            space: neuromita::knowledge::embedding::EmbeddingSpace::new(
                "fixture",
                "partial-source-atomicity",
                "v1",
                2,
            )
            .unwrap(),
            queries: std::sync::atomic::AtomicUsize::new(0),
            documents: std::sync::atomic::AtomicUsize::new(0),
            failed_archived: std::sync::atomic::AtomicBool::new(false),
        }
    }
}

impl neuromita::knowledge::embedding::EmbeddingProvider for PartiallyFailedSourceEmbedding {
    fn space(&self) -> &neuromita::knowledge::embedding::EmbeddingSpace {
        &self.space
    }

    fn embed(
        &self,
        purpose: neuromita::knowledge::embedding::EmbeddingPurpose,
        text: String,
    ) -> neuromita::knowledge::embedding::EmbeddingFuture<
        '_,
        neuromita::knowledge::embedding::Embedding,
    > {
        use neuromita::knowledge::embedding::{Embedding, EmbeddingError, EmbeddingPurpose};
        use std::sync::atomic::Ordering;
        Box::pin(async move {
            match purpose {
                EmbeddingPurpose::Query => {
                    self.queries.fetch_add(1, Ordering::SeqCst);
                }
                EmbeddingPurpose::Document => {
                    self.documents.fetch_add(1, Ordering::SeqCst);
                    if text.contains("Archived marble lantern")
                        && !self.failed_archived.swap(true, Ordering::SeqCst)
                    {
                        return Err(EmbeddingError::Transport(
                            "archived History source failed after earlier embeddings".into(),
                        ));
                    }
                }
            }
            Embedding::new(vec![1.0, 0.0], &self.space)
        })
    }
}

#[tokio::test]
async fn partial_memory_history_embedding_failure_never_commits_partial_cache_or_prompt() {
    use neuromita::{
        api::CharacterApi,
        knowledge::semantic_memory::{SemanticMemoryRetriever, SemanticRetrievalFilter},
        memory::{MemoryCommand, MemoryId, MemoryPriority, MemoryRecord},
    };
    use std::sync::atomic::Ordering;

    let _lock = ONE_APP.lock().await;
    for warm_memory_cache in [false, true] {
        let (tx, mut calls) = mpsc::unbounded_channel();
        let provider = Arc::new(PartiallyFailedSourceEmbedding::new());
        let retriever = Arc::new(SemanticMemoryRetriever::new(provider.clone(), 32).unwrap());
        let mut application = config(tx);
        application.knowledge = KnowledgeRetrieval::semantic(retriever.clone());
        let app = ApplicationLifecycle::start(application).await.unwrap();
        let owner = CharacterApi::get(CharacterId::Crazy).unwrap();
        let memory = MemoryRecord::fact(
            MemoryId::new(),
            MemoryPriority::Critical,
            "Marble lantern is kept in the character Memory",
        );
        let memory_id = memory.id;
        owner
            .edit_memories(
                owner.memories().await.unwrap(),
                vec![MemoryCommand::ImportRecord {
                    record: memory.clone(),
                }],
            )
            .await
            .unwrap();
        let archived = ChatApi::publish_message(
            CharacterId::Crazy,
            UserInput::new("Archived marble lantern photo in the hidden gallery".into()).unwrap(),
        )
        .unwrap();
        ChatApi::publish_message(
            CharacterId::Crazy,
            UserInput::new("Current conversation".into()).unwrap(),
        )
        .unwrap();

        if warm_memory_cache {
            retriever
                .retrieve_filtered(
                    CharacterId::Crazy,
                    &[memory],
                    "Marble lantern",
                    SemanticRetrievalFilter::all(),
                )
                .await
                .unwrap();
            assert_eq!(retriever.preview_cache_clear().total_entries, 1);
        }

        let previous = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
        SettingsApi::replace(
            previous.revision,
            HistoryGenerationSettings {
                mode: HistoryGenerationMode::Vector,
                max_results: 2,
                active_messages: 1,
                ..previous.value
            },
        )
        .unwrap();
        let failed = ChatApi::initiate(InitiateRequest::new(
            CharacterId::Crazy,
            "Marble lantern",
            RequestSource::Presenter,
        ))
        .unwrap();
        let outcome = timeout(Duration::from_secs(5), failed.wait())
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(
                outcome.state,
                RequestState::Finished(RequestOutcome::TextGenerationFailed(_))
            ),
            "{outcome:?}"
        );
        assert!(calls.try_recv().is_err(), "partial source leaked to LLM");
        assert!(provider.failed_archived.load(Ordering::SeqCst));
        assert_eq!(
            retriever.preview_cache_clear().total_entries,
            usize::from(warm_memory_cache),
            "a failed multi-source retrieval must not publish any newly embedded document"
        );

        let retry = ChatApi::initiate(InitiateRequest::new(
            CharacterId::Crazy,
            "Marble lantern",
            RequestSource::Presenter,
        ))
        .unwrap();
        let call = next_call(&mut calls).await;
        let evidence = call.input.prepared_knowledge.as_deref().unwrap_or("");
        assert!(evidence.contains(&memory_id.0.to_string()), "{evidence}");
        assert!(evidence.contains(&archived.0.to_string()), "{evidence}");
        assert!(evidence.contains("Archived marble lantern"), "{evidence}");
        call.reply.send("Sources restored".into()).unwrap();
        assert!(matches!(
            timeout(Duration::from_secs(5), retry.wait())
                .await
                .unwrap()
                .unwrap()
                .state,
            RequestState::Finished(RequestOutcome::Success(_))
        ));
        assert_eq!(retriever.preview_cache_clear().total_entries, 2);
        assert_eq!(
            provider.documents.load(Ordering::SeqCst),
            if warm_memory_cache { 3 } else { 4 },
            "retry must recompute each source whose embedding was not committed"
        );
        assert_eq!(
            provider.queries.load(Ordering::SeqCst),
            if warm_memory_cache { 3 } else { 2 }
        );
        assert!(calls.try_recv().is_err());
        app.shutdown().await.unwrap();
    }
}

struct TransientJointReranker {
    calls: std::sync::atomic::AtomicUsize,
}

impl neuromita::knowledge::reranking::RerankProvider for TransientJointReranker {
    fn score<'a>(
        &'a self,
        _: &'a str,
        texts: &'a [String],
    ) -> neuromita::knowledge::reranking::RerankFuture<'a> {
        use neuromita::knowledge::embedding::EmbeddingError;
        use std::sync::atomic::Ordering;
        Box::pin(async move {
            if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err(EmbeddingError::Transport(
                    "partial joint-source reranker failed before result publication".into(),
                ));
            }
            Ok(texts.iter().map(|_| 0.5).collect())
        })
    }
}

#[tokio::test]
async fn failed_joint_reranker_never_publishes_partial_sources_and_retry_reuses_valid_cache() {
    use neuromita::{
        api::CharacterApi,
        knowledge::{reranking::RerankPolicy, semantic_memory::SemanticMemoryRetriever},
        memory::{MemoryCommand, MemoryId, MemoryPriority, MemoryRecord},
    };
    use std::sync::atomic::Ordering;

    let _lock = ONE_APP.lock().await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let provider = Arc::new(JointEmbedding::new());
    let reranker = Arc::new(TransientJointReranker {
        calls: std::sync::atomic::AtomicUsize::new(0),
    });
    let retriever = Arc::new(
        SemanticMemoryRetriever::new(provider.clone(), 32)
            .unwrap()
            .with_reranker(
                reranker.clone(),
                RerankPolicy {
                    alpha: 1.0,
                    limit: 4,
                },
            )
            .unwrap(),
    );
    let mut application = config(tx);
    application.knowledge = KnowledgeRetrieval::semantic(retriever.clone());
    let app = ApplicationLifecycle::start(application).await.unwrap();
    let owner = CharacterApi::get(CharacterId::Crazy).unwrap();
    let memory = MemoryRecord::fact(
        MemoryId::new(),
        MemoryPriority::Critical,
        "Indigo compass is stored in Memory",
    );
    let memory_id = memory.id;
    owner
        .edit_memories(
            owner.memories().await.unwrap(),
            vec![MemoryCommand::ImportRecord { record: memory }],
        )
        .await
        .unwrap();
    let archived = ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("Indigo compass is pictured in the archived gallery".into()).unwrap(),
    )
    .unwrap();
    ChatApi::publish_message(
        CharacterId::Crazy,
        UserInput::new("Current unrelated message".into()).unwrap(),
    )
    .unwrap();
    let settings = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
    SettingsApi::replace(
        settings.revision,
        HistoryGenerationSettings {
            mode: HistoryGenerationMode::Fusion,
            max_results: 2,
            active_messages: 1,
            ..settings.value
        },
    )
    .unwrap();

    let failed = ChatApi::initiate(InitiateRequest::new(
        CharacterId::Crazy,
        "Indigo compass",
        RequestSource::Presenter,
    ))
    .unwrap();
    let outcome = timeout(Duration::from_secs(5), failed.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(
            outcome.state,
            RequestState::Finished(RequestOutcome::TextGenerationFailed(_))
        ),
        "{outcome:?}"
    );
    assert!(
        calls.try_recv().is_err(),
        "failed reranker leaked partial source evidence"
    );
    assert_eq!(reranker.calls.load(Ordering::SeqCst), 1);
    assert_eq!(retriever.preview_cache_clear().total_entries, 2);

    let retry = ChatApi::initiate(InitiateRequest::new(
        CharacterId::Crazy,
        "Indigo compass",
        RequestSource::Presenter,
    ))
    .unwrap();
    let call = next_call(&mut calls).await;
    let evidence = call.input.prepared_knowledge.as_deref().unwrap_or("");
    assert!(evidence.contains(&memory_id.0.to_string()), "{evidence}");
    assert!(evidence.contains(&archived.0.to_string()), "{evidence}");
    call.reply.send("Both sources accepted".into()).unwrap();
    assert!(matches!(
        timeout(Duration::from_secs(5), retry.wait())
            .await
            .unwrap()
            .unwrap()
            .state,
        RequestState::Finished(RequestOutcome::Success(_))
    ));
    assert_eq!(reranker.calls.load(Ordering::SeqCst), 2);
    assert_eq!(provider.queries.load(Ordering::SeqCst), 2);
    assert_eq!(provider.documents.load(Ordering::SeqCst), 1);
    assert_eq!(retriever.preview_cache_clear().total_entries, 2);
    assert!(calls.try_recv().is_err());
    app.shutdown().await.unwrap();
}

#[tokio::test]
async fn only_accepted_scoped_history_survives_short_followups_and_expires() {
    let _lock = ONE_APP.lock().await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let app = ApplicationLifecycle::start(config(tx)).await.unwrap();
    let character = CharacterId::Crazy;
    let settings = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
    SettingsApi::replace(
        settings.revision,
        HistoryGenerationSettings {
            mode: HistoryGenerationMode::Keyword,
            active_messages: 1,
            query_tail: Some(HistoryQueryTail {
                messages: 0,
                ..Default::default()
            }),
            ..settings.value
        },
    )
    .unwrap();
    ChatApi::publish_message(
        character,
        UserInput::new("Aquamarine private location".into()).unwrap(),
    )
    .unwrap();
    for (actor, text, expected) in [
        (character, "Aquamarine", true),
        (CharacterId::Kind, "А потом?", false),
        (character, "А потом?", true),
        (character, "Tell me more!", true),
        (character, "а дальше?", true),
        (character, "Продолжай", false),
        (character, "Aquamarine", true),
        (character, "А потом про кухню?", false),
        (character, "Go on", false),
    ] {
        let cue = ChatApi::publish_message(actor, UserInput::new(text.into()).unwrap()).unwrap();
        let request =
            ChatApi::reply(ReplyRequest::new(actor, cue, RequestSource::Presenter)).unwrap();
        let call = next_call(&mut calls).await;
        let evidence = call.input.prepared_knowledge.as_deref().unwrap_or("");
        assert_eq!(
            evidence.contains("private location"),
            expected,
            "{actor:?} {text}: {evidence}"
        );
        call.reply.send("OK".into()).unwrap();
        let finished = timeout(Duration::from_secs(5), request.wait())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            finished.state,
            RequestState::Finished(RequestOutcome::Success(_))
        ));
    }
    app.shutdown().await.unwrap();
}

#[tokio::test]
async fn followup_resolves_live_memory_and_drops_deleted_source() {
    use neuromita::{
        api::CharacterApi,
        memory::{MemoryCommand, MemoryId, MemoryPriority, MemoryRecord},
    };
    let _lock = ONE_APP.lock().await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let app = ApplicationLifecycle::start(config(tx)).await.unwrap();
    let character = CharacterId::Crazy;
    let owner = CharacterApi::get(character).unwrap();
    let id = MemoryId::new();
    let settings = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
    SettingsApi::replace(
        settings.revision,
        HistoryGenerationSettings {
            mode: HistoryGenerationMode::Fts,
            active_messages: 8,
            query_tail: Some(HistoryQueryTail {
                messages: 0,
                ..Default::default()
            }),
            ..settings.value
        },
    )
    .unwrap();
    for (command, text, original, updated) in [
        (
            MemoryCommand::ImportRecord {
                record: MemoryRecord::fact(id, MemoryPriority::Critical, "Orchid original account"),
            },
            "Orchid",
            true,
            false,
        ),
        (
            MemoryCommand::Update {
                id,
                priority: None,
                content: "Updated account".into(),
            },
            "Почему она так сделала?",
            false,
            true,
        ),
        (
            MemoryCommand::SoftDelete { id },
            "What happened next?",
            false,
            false,
        ),
    ] {
        owner
            .edit_memories(owner.memories().await.unwrap(), vec![command])
            .await
            .unwrap();
        let cue =
            ChatApi::publish_message(character, UserInput::new(text.into()).unwrap()).unwrap();
        let request =
            ChatApi::reply(ReplyRequest::new(character, cue, RequestSource::Presenter)).unwrap();
        let call = next_call(&mut calls).await;
        let evidence = call.input.prepared_knowledge.as_deref().unwrap_or("");
        assert_eq!(
            evidence.contains("original account"),
            original,
            "{text}: {evidence}"
        );
        assert_eq!(
            evidence.contains("Updated account"),
            updated,
            "{text}: {evidence}"
        );
        call.reply.send("OK".into()).unwrap();
        let finished = timeout(Duration::from_secs(5), request.wait())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            finished.state,
            RequestState::Finished(RequestOutcome::Success(_))
        ));
    }
    app.shutdown().await.unwrap();
}

#[tokio::test]
async fn topic_is_invalidated_by_reselection_and_reset_drops_late_provider() {
    let _lock = ONE_APP.lock().await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let app = ApplicationLifecycle::start(config(tx)).await.unwrap();
    let character = CharacterId::Crazy;
    let settings = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
    SettingsApi::replace(
        settings.revision,
        HistoryGenerationSettings {
            mode: HistoryGenerationMode::Keyword,
            active_messages: 1,
            query_tail: Some(HistoryQueryTail {
                messages: 0,
                ..Default::default()
            }),
            ..settings.value
        },
    )
    .unwrap();
    ChatApi::publish_message(
        character,
        UserInput::new("Quartz hidden location".into()).unwrap(),
    )
    .unwrap();
    for (index, (text, expected)) in [
        ("Quartz", true),
        ("А потом?", false),
        ("Quartz", true),
        ("А потом?", true),
        ("Tell me more", false),
    ]
    .into_iter()
    .enumerate()
    {
        if index == 1 {
            let selection = app.timeline_selection();
            app.select_timeline_branch(selection.branch_id, selection)
                .unwrap();
        }
        let cue =
            ChatApi::publish_message(character, UserInput::new(text.into()).unwrap()).unwrap();
        let request =
            ChatApi::reply(ReplyRequest::new(character, cue, RequestSource::Presenter)).unwrap();
        let call = next_call(&mut calls).await;
        let evidence = call.input.prepared_knowledge.as_deref().unwrap_or("");
        assert_eq!(
            evidence.contains("hidden location"),
            expected,
            "turn {index}: {evidence}"
        );
        if index == 3 {
            app.reset_character_context(
                app.timeline_selection(),
                character,
                neuromita::timeline::EventId::new(),
            )
            .unwrap();
            let finished = timeout(Duration::from_secs(5), request.wait())
                .await
                .unwrap()
                .unwrap();
            assert!(matches!(finished.state, RequestState::Cancelled));
            assert!(call.reply.send("stale".into()).is_err());
        } else {
            call.reply.send("OK".into()).unwrap();
            let finished = timeout(Duration::from_secs(5), request.wait())
                .await
                .unwrap()
                .unwrap();
            assert!(matches!(
                finished.state,
                RequestState::Finished(RequestOutcome::Success(_))
            ));
        }
    }
    app.shutdown().await.unwrap();
}

#[test]
fn continuity_defaults_keep_old_history_profiles_roundtrippable() {
    let old = serde_json::json!({
        "mode": "keyword", "max_results": 4, "max_content_chars": 600, "active_messages": 8
    });
    let mut policy: HistoryGenerationSettings = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(serde_json::to_value(policy).unwrap(), old);
    let mut custom = policy;
    custom.use_relations = false;
    custom.use_rrf = false;
    custom.use_reranker = false;
    custom.method_weights.keyword = 75;
    let saved = serde_json::to_value(custom).unwrap();
    assert_eq!(
        serde_json::from_value::<HistoryGenerationSettings>(saved).unwrap(),
        custom
    );
    assert!(policy.continuity.enabled);
    assert_eq!(policy.continuity.turns, 4);
    assert_eq!(policy.continuity.max_records, 4);
    assert_eq!(policy.continuity.decay_percent, 70);
    for (turns, records, decay, valid) in [
        (1, 1, 10, true),
        (20, 8, 95, true),
        (0, 1, 70, false),
        (21, 1, 70, false),
        (4, 0, 70, false),
        (4, 9, 70, false),
        (4, 4, 9, false),
        (4, 4, 96, false),
    ] {
        policy.continuity.turns = turns;
        policy.continuity.max_records = records;
        policy.continuity.decay_percent = decay;
        assert_eq!(policy.validate().is_ok(), valid);
    }
}

#[tokio::test]
async fn continuity_limits_decay_and_opt_out_apply_to_live_replies() {
    let _lock = ONE_APP.lock().await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let app = ApplicationLifecycle::start(config(tx)).await.unwrap();
    let actor = CharacterId::Crazy;
    for text in [
        "Beryl Jade Agate location one",
        "Beryl Jade Agate location two",
        "Beryl Jade Agate location three",
        "Beryl Jade Agate location four",
    ] {
        ChatApi::publish_message(actor, UserInput::new(text.into()).unwrap()).unwrap();
    }
    let snapshot = SettingsApi::snapshot::<HistoryGenerationSettings>().unwrap();
    let mut policy = HistoryGenerationSettings {
        mode: HistoryGenerationMode::Keyword,
        active_messages: 1,
        query_tail: Some(HistoryQueryTail {
            messages: 0,
            ..Default::default()
        }),
        ..snapshot.value
    };
    policy.continuity.max_records = 3;
    policy.continuity.decay_percent = 50;
    policy.continuity.turns = 3;
    SettingsApi::replace(snapshot.revision, policy).unwrap();
    for (i, (text, count)) in [
        ("Beryl", 4),
        ("А потом?", 2),
        ("Дальше?", 1),
        ("Go on", 0),
        ("Jade", 4),
        ("Tell me more", 0),
        ("Agate", 4),
        ("Продолжи", 0),
    ]
    .into_iter()
    .enumerate()
    {
        if i == 5 {
            SettingsApi::edit::<HistoryGenerationSettings>(|s| s.continuity.enabled = false)
                .unwrap();
        }
        let cue = ChatApi::publish_message(actor, UserInput::new(text.into()).unwrap()).unwrap();
        let request =
            ChatApi::reply(ReplyRequest::new(actor, cue, RequestSource::Presenter)).unwrap();
        let call = next_call(&mut calls).await;
        let evidence = call.input.prepared_knowledge.as_deref().unwrap_or("");
        assert_eq!(
            evidence.matches("Beryl Jade Agate location").count(),
            count,
            "step {i}: {evidence}"
        );
        call.reply.send("OK".into()).unwrap();
        let finished = timeout(Duration::from_secs(5), request.wait())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            finished.state,
            RequestState::Finished(RequestOutcome::Success(_))
        ));
    }
    app.shutdown().await.unwrap();
}

#[tokio::test]
async fn followup_uses_original_question_for_new_facts_within_the_authorized_tail() {
    use neuromita::{
        api::CharacterApi,
        memory::{MemoryCommand, MemoryId, MemoryPriority, MemoryRecord},
        settings::HistoryQueryRole,
    };
    let _lock = ONE_APP.lock().await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let app = ApplicationLifecycle::start(config(tx)).await.unwrap();
    let actor = CharacterId::Kind;
    let owner = CharacterApi::get(actor).unwrap();
    for (mode, role, count, enabled, subject, expected) in [
        (
            HistoryGenerationMode::Keyword,
            HistoryQueryRole::Conversation,
            1,
            true,
            "Кварцит",
            true,
        ),
        (
            HistoryGenerationMode::Fts,
            HistoryQueryRole::Player,
            1,
            true,
            "Амазонит",
            true,
        ),
        (
            HistoryGenerationMode::Keyword,
            HistoryQueryRole::Assistant,
            1,
            true,
            "Малахит",
            false,
        ),
        (
            HistoryGenerationMode::Fts,
            HistoryQueryRole::Conversation,
            0,
            true,
            "Селенит",
            false,
        ),
        (
            HistoryGenerationMode::Keyword,
            HistoryQueryRole::Conversation,
            1,
            false,
            "Аметист",
            false,
        ),
    ] {
        SettingsApi::edit::<HistoryGenerationSettings>(|settings| {
            settings.mode = mode;
            settings.active_messages = 16;
            settings.query_tail = Some(HistoryQueryTail {
                messages: count,
                role,
                ..Default::default()
            });
            settings.continuity.enabled = enabled;
            settings.continuity.turns = 3;
        })
        .unwrap();
        let fact = format!("{subject} — найденный минерал");
        for (index, text) in [subject, "А потом?", "Tell me more", "Дальше?"]
            .into_iter()
            .enumerate()
        {
            if index == 2 {
                owner
                    .edit_memories(
                        owner.memories().await.unwrap(),
                        vec![MemoryCommand::ImportRecord {
                            record: MemoryRecord::fact(
                                MemoryId::new(),
                                MemoryPriority::Critical,
                                fact.clone(),
                            ),
                        }],
                    )
                    .await
                    .unwrap();
            }
            let cue =
                ChatApi::publish_message(actor, UserInput::new(text.into()).unwrap()).unwrap();
            let request =
                ChatApi::reply(ReplyRequest::new(actor, cue, RequestSource::Presenter)).unwrap();
            let call = next_call(&mut calls).await;
            let evidence = call.input.prepared_knowledge.as_deref().unwrap_or("");
            assert_eq!(
                evidence.contains(&fact),
                index == 2 && expected,
                "{subject} {text}: {evidence}"
            );
            call.reply.send("OK".into()).unwrap();
            let done = timeout(Duration::from_secs(5), request.wait())
                .await
                .unwrap()
                .unwrap();
            assert!(matches!(
                done.state,
                RequestState::Finished(RequestOutcome::Success(_))
            ));
        }
    }
    app.shutdown().await.unwrap();
}

#[cfg(feature = "sqlite-system")]
#[tokio::test]
async fn graph_topic_does_not_resume_after_roundtrip_to_a_checkpoint_fork() {
    use neuromita::{
        api::CharacterApi,
        memory::{MemoryCommand, MemoryRelation},
        timeline::{
            TimelineConfig,
            domain::{BranchId, EventDraft, EventKind, SessionId, TimelineRepository},
            storage::SqliteTimelineRepository,
        },
    };
    let _lock = ONE_APP.lock().await;
    let database = std::env::temp_dir().join(format!("graph-fork-{}.db", uuid::Uuid::new_v4()));
    let (session, root, child) = (SessionId::new(), BranchId::new(), BranchId::new());
    {
        let mut repo = SqliteTimelineRepository::open(&database).unwrap();
        repo.create_session(session, root).unwrap();
        let mut checkpoint = EventDraft::new(EventKind::Checkpoint);
        checkpoint
            .payload
            .insert("snapshot".into(), serde_json::json!({"state": "before"}));
        let id = checkpoint.id;
        repo.append(
            root,
            0,
            "checkpoint",
            serde_json::json!({}),
            vec![checkpoint],
        )
        .unwrap();
        repo.fork(root, id, child).unwrap();
    }
    let (tx, mut calls) = mpsc::unbounded_channel();
    let mut application = config(tx);
    application.timeline = TimelineConfig::Sqlite {
        database: database.clone(),
        session,
        root,
    };
    let app = ApplicationLifecycle::start(application).await.unwrap();
    let actor = CharacterId::Kind;
    let owner = CharacterApi::get(actor).unwrap();
    owner
        .edit_memories(
            owner.memories().await.unwrap(),
            vec![MemoryCommand::LinkEntities(MemoryRelation {
                subject: "Zircon".into(),
                predicate: "near".into(),
                object: "Amber".into(),
            })],
        )
        .await
        .unwrap();
    SettingsApi::edit::<HistoryGenerationSettings>(|s| {
        s.mode = HistoryGenerationMode::Keyword;
        s.active_messages = 32;
        s.query_tail = Some(HistoryQueryTail {
            messages: 0,
            ..Default::default()
        });
    })
    .unwrap();
    for (index, (text, expected)) in [
        ("Zircon", true),
        ("Go on", true),
        ("Tell me more", false),
        ("Zircon", true),
    ]
    .into_iter()
    .enumerate()
    {
        if index == 2 {
            let other = app
                .select_timeline_branch(child, app.timeline_selection())
                .unwrap();
            assert_eq!(other.branch_id, child);
            app.select_timeline_branch(root, other).unwrap();
        }
        let cue = ChatApi::publish_message(actor, UserInput::new(text.into()).unwrap()).unwrap();
        let request =
            ChatApi::reply(ReplyRequest::new(actor, cue, RequestSource::Presenter)).unwrap();
        let call = next_call(&mut calls).await;
        let evidence = call.input.prepared_knowledge.as_deref().unwrap_or_default();
        assert_eq!(
            evidence.contains("Zircon -> near -> Amber"),
            expected,
            "{index}: {evidence}"
        );
        call.reply.send("OK".into()).unwrap();
        let done = timeout(Duration::from_secs(5), request.wait())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            done.state,
            RequestState::Finished(RequestOutcome::Success(_))
        ));
    }
    drop(owner);
    app.shutdown().await.unwrap();
    for suffix in ["", "-shm", "-wal"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", database.display()));
    }
}

#[tokio::test]
async fn graph_followups_share_the_record_budget_and_stop_on_reselection() {
    use neuromita::{
        api::CharacterApi,
        knowledge::{retrieval_fusion::FusionMode, semantic_memory::SemanticMemoryRetriever},
        memory::{MemoryCommand, MemoryPriority, MemoryRelation},
    };
    let _lock = ONE_APP.lock().await;
    for mode in [HistoryGenerationMode::Fts, HistoryGenerationMode::Fusion] {
        let (tx, mut calls) = mpsc::unbounded_channel();
        let mut application = config(tx);
        if mode == HistoryGenerationMode::Fusion {
            application.knowledge = KnowledgeRetrieval::semantic_fusion(
                Arc::new(
                    SemanticMemoryRetriever::new(Arc::new(JointEmbedding::new()), 32).unwrap(),
                ),
                FusionMode::Union,
            )
            .unwrap();
        }
        let app = ApplicationLifecycle::start(application).await.unwrap();
        let actor = CharacterId::Kind;
        let owner = CharacterApi::get(actor).unwrap();
        let mut commands = vec![MemoryCommand::Add {
            priority: MemoryPriority::High,
            content: "Zircon mineral specimen".into(),
        }];
        for object in ["Amber", "Beryl", "Coral"] {
            commands.push(MemoryCommand::LinkEntities(MemoryRelation {
                subject: "Zircon".into(),
                predicate: "near".into(),
                object: object.into(),
            }));
        }
        owner
            .edit_memories(owner.memories().await.unwrap(), commands)
            .await
            .unwrap();
        SettingsApi::edit::<HistoryGenerationSettings>(|s| {
            s.mode = mode;
            s.active_messages = 32;
            s.query_tail = Some(HistoryQueryTail {
                messages: 0,
                ..Default::default()
            });
            s.continuity.max_records = 2;
            s.continuity.decay_percent = 90;
        })
        .unwrap();
        for (index, (text, links)) in [
            ("Zircon", 3),
            ("А потом?", 1),
            ("Zircon", 3),
            ("Tell me more", 0),
            ("Zircon", 3),
            ("Go on", 0),
        ]
        .into_iter()
        .enumerate()
        {
            if index == 3 {
                let selection = app.timeline_selection();
                app.select_timeline_branch(selection.branch_id, selection)
                    .unwrap();
            }
            if index == 5 {
                SettingsApi::edit::<HistoryGenerationSettings>(|s| s.continuity.enabled = false)
                    .unwrap();
            }
            let cue =
                ChatApi::publish_message(actor, UserInput::new(text.into()).unwrap()).unwrap();
            let request =
                ChatApi::reply(ReplyRequest::new(actor, cue, RequestSource::Presenter)).unwrap();
            let call = next_call(&mut calls).await;
            let evidence = call.input.prepared_knowledge.as_deref().unwrap_or("");
            assert_eq!(
                evidence.matches("Zircon -> near ->").count(),
                links,
                "{mode:?} {index}: {evidence}"
            );
            if index == 1 {
                assert_eq!(
                    evidence.matches("mineral specimen").count(),
                    1,
                    "{mode:?}: {evidence}"
                );
            }
            call.reply.send("OK".into()).unwrap();
            let done = timeout(Duration::from_secs(5), request.wait())
                .await
                .unwrap()
                .unwrap();
            assert!(matches!(
                done.state,
                RequestState::Finished(RequestOutcome::Success(_))
            ));
        }
        app.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn graph_followups_decay_expire_and_recheck_the_current_projection() {
    use neuromita::{
        api::CharacterApi,
        memory::{MemoryCommand, MemoryPriority, MemoryRelation},
    };
    let _lock = ONE_APP.lock().await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let app = ApplicationLifecycle::start(config(tx)).await.unwrap();
    let actor = CharacterId::Kind;
    let owner = CharacterApi::get(actor).unwrap();
    let added = owner
        .edit_memories(
            owner.memories().await.unwrap(),
            vec![MemoryCommand::Add {
                priority: MemoryPriority::Normal,
                content: "Geological notes".into(),
            }],
        )
        .await
        .unwrap();
    let source = added.snapshot.records()[0].id;
    let revision = added.snapshot.source_revision(source).unwrap();
    let edges = |n: usize| {
        (0..n)
            .map(|i| MemoryRelation {
                subject: "Zircon".into(),
                predicate: "near".into(),
                object: format!("Location{i}"),
            })
            .collect()
    };
    owner
        .edit_memories(
            added.snapshot,
            vec![MemoryCommand::ReplaceExtractedRelations {
                source,
                expected_revision: revision,
                relations: edges(4),
            }],
        )
        .await
        .unwrap();
    SettingsApi::edit::<HistoryGenerationSettings>(|s| {
        s.mode = HistoryGenerationMode::Keyword;
        s.active_messages = 32;
        s.query_tail = Some(HistoryQueryTail {
            messages: 0,
            ..Default::default()
        });
        s.continuity.max_records = 3;
        s.continuity.decay_percent = 50;
        s.continuity.turns = 3;
    })
    .unwrap();
    for (i, (speaker, text, count)) in [
        (actor, "Zircon", 4),
        (actor, "А потом?", 2),
        (actor, "Дальше?", 1),
        (actor, "Go on", 0),
        (actor, "Zircon", 4),
        (CharacterId::Crazy, "А потом?", 0),
        (actor, "Tell me more", 2),
        (actor, "Other subject", 0),
        (actor, "Go on", 0),
        (actor, "Zircon", 4),
        (actor, "Tell me more", 0),
    ]
    .into_iter()
    .enumerate()
    {
        if i == 10 {
            owner
                .edit_memories(
                    owner.memories().await.unwrap(),
                    vec![MemoryCommand::ReplaceExtractedRelations {
                        source,
                        expected_revision: revision,
                        relations: Vec::new(),
                    }],
                )
                .await
                .unwrap();
        }
        let cue = ChatApi::publish_message(speaker, UserInput::new(text.into()).unwrap()).unwrap();
        let request =
            ChatApi::reply(ReplyRequest::new(speaker, cue, RequestSource::Presenter)).unwrap();
        let call = next_call(&mut calls).await;
        let evidence = call.input.prepared_knowledge.as_deref().unwrap_or("");
        assert_eq!(
            evidence.matches("Zircon -> near -> Location").count(),
            count,
            "step {i}: {evidence}"
        );
        call.reply.send("OK".into()).unwrap();
        let done = timeout(Duration::from_secs(5), request.wait())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            done.state,
            RequestState::Finished(RequestOutcome::Success(_))
        ));
    }
    app.shutdown().await.unwrap();
}

#[tokio::test]
async fn bilingual_names_reach_memory_entities_and_relations_without_exposing_other_actors() {
    use neuromita::{
        api::CharacterApi,
        memory::{MemoryCommand, MemoryId, MemoryPriority, MemoryRecord, MemoryRelation},
    };
    let _lock = ONE_APP.lock().await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let app = ApplicationLifecycle::start(config(tx)).await.unwrap();
    let actor = CharacterId::Kind;
    let owner = CharacterApi::get(actor).unwrap();
    let mut tag = MemoryRecord::fact(MemoryId::new(), MemoryPriority::Normal, "Hidden notebook");
    tag.entities = vec!["Cappie".into()];
    owner
        .edit_memories(
            owner.memories().await.unwrap(),
            vec![
                MemoryCommand::ImportRecord { record: tag },
                MemoryCommand::ImportRecord {
                    record: MemoryRecord::fact(
                        MemoryId::new(),
                        MemoryPriority::Normal,
                        "Мила вернула книгу",
                    ),
                },
                MemoryCommand::LinkEntities(MemoryRelation {
                    subject: "Cappie".into(),
                    predicate: "owns".into(),
                    object: "Compass".into(),
                }),
            ],
        )
        .await
        .unwrap();
    for (mode, use_relations) in [
        (HistoryGenerationMode::Keyword, true),
        (HistoryGenerationMode::Fts, true),
        (HistoryGenerationMode::KeywordFts, false),
    ] {
        SettingsApi::edit::<HistoryGenerationSettings>(|settings| {
            settings.mode = mode;
            settings.use_relations = use_relations;
            settings.active_messages = 16;
            settings.query_tail = Some(HistoryQueryTail {
                messages: 0,
                ..Default::default()
            });
        })
        .unwrap();
        for (speaker, query, notebook, book) in [
            (actor, "С Кепочкой", true, false),
            (actor, "Mila", false, true),
            (actor, "Милан", false, false),
            (CharacterId::Crazy, "С Кепочкой", false, false),
        ] {
            let cue =
                ChatApi::publish_message(speaker, UserInput::new(query.into()).unwrap()).unwrap();
            let request =
                ChatApi::reply(ReplyRequest::new(speaker, cue, RequestSource::Presenter)).unwrap();
            let call = next_call(&mut calls).await;
            let evidence = call.input.prepared_knowledge.as_deref().unwrap_or("");
            assert_eq!(
                evidence.contains("Hidden notebook"),
                notebook,
                "{query}: {evidence}"
            );
            assert_eq!(
                evidence.contains("Cappie -> owns -> Compass"),
                notebook && use_relations,
                "{query}: {evidence}"
            );
            assert_eq!(
                evidence.contains("Мила вернула книгу"),
                book,
                "{query}: {evidence}"
            );
            call.reply.send("OK".into()).unwrap();
            let done = timeout(Duration::from_secs(5), request.wait())
                .await
                .unwrap()
                .unwrap();
            assert!(matches!(
                done.state,
                RequestState::Finished(RequestOutcome::Success(_))
            ));
        }
    }
    app.shutdown().await.unwrap();
}
