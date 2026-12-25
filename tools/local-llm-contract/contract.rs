// Stage as a single integration target in a disposable full checkout. See the contract.
include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/native_model_controller.rs"));

mod contract_419 {
    use super::{Fixture, NativeControllerError, NativeFailure, NativeModelError, NativePhase};
    use neuromita::{
        api::{CharacterApi, PresetApi},
        app::{ApplicationConfig, ApplicationLifecycle, RuntimeLimits},
        character::CharacterId,
        generation::{
            FallbackPreset, GenerationError, GenerationInput, GenerationPreset, GenerationProvider,
            PresetCatalogError, PresetDefinition, PresetId, PresetRecord, ProviderFuture,
            ProviderKind, ProviderTemplate, ResponseGenerator, StructuredResponse,
            openai::OpenAiTemplate,
        },
        request::{CancelResult, RequestHandle, RequestOutcome, RequestState},
    };
    use std::{num::NonZeroUsize, sync::Arc, time::Duration};
    use tokio::{
        sync::{mpsc, oneshot},
        time::timeout,
    };

    const WAIT: Duration = Duration::from_secs(8);
    const ACTOR: CharacterId = CharacterId::Crazy;

    fn preset(model: &str) -> PresetRecord {
        let source = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tools/local-llm-contract/preset.json"
        ));
        let mut record: PresetRecord = serde_json::from_str(source).unwrap();
        let PresetDefinition::OpenAi(config) = &mut record.definition else { panic!() };
        assert_eq!(config.model, "native-test");
        assert!(config.credential.is_none() && record.resilience.is_empty());
        config.model = model.to_owned();
        record.name = model.to_owned();
        record
    }

    type Answer = Result<StructuredResponse, GenerationError>;
    #[derive(Debug)]
    struct Call {
        model: String,
        answer: oneshot::Sender<Answer>,
    }
    struct Probe(mpsc::UnboundedSender<Call>);

    impl GenerationProvider for Probe {
        fn kind(&self) -> ProviderKind { ProviderKind::OpenAi }

        fn generate(&self, _: GenerationInput, template: ProviderTemplate) -> ProviderFuture<'_> {
            Box::pin(async move {
                assert_eq!(template.kind(), self.kind());
                let (answer, response) = oneshot::channel();
                self.0.send(Call { model: template.model().to_owned(), answer }).unwrap();
                response.await.expect("test driver dropped a pending request")
            })
        }
    }

    async fn call(rx: &mut mpsc::UnboundedReceiver<Call>, expected: &str) -> oneshot::Sender<Answer> {
        let next = timeout(WAIT, rx.recv()).await.unwrap().unwrap();
        assert_eq!(next.model, expected, "unexpected retry or route");
        next.answer
    }

    async fn finish(handle: &RequestHandle) -> RequestState {
        timeout(WAIT, handle.wait()).await.unwrap().unwrap().state.clone()
    }

    async fn success(handle: &RequestHandle, text: &str) {
        let state = finish(handle).await;
        assert!(matches!(state, RequestState::Finished(RequestOutcome::Success(ref r))
            if r.text.as_ref() == text), "{state:?}");
    }

    fn active(app: &ApplicationLifecycle, id: PresetId) -> u64 {
        let view = app.presenter().presets.snapshot();
        assert_eq!(view.assignments.active, Some(id));
        view.revision
    }

    #[tokio::test]
    async fn routes_and_failures() {
        let package = Fixture::new();
        let mut native = package.controller();
        let selection = package.selection();
        let PresetDefinition::OpenAi(config) = preset("bootstrap").definition else { panic!() };
        let initial = ProviderTemplate::OpenAi(OpenAiTemplate::new(config, None).unwrap());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let provider: Arc<dyn GenerationProvider> = Arc::new(Probe(tx));
        let generator = ResponseGenerator::new([provider]).unwrap();
        let n = NonZeroUsize::new(16).unwrap();
        let limits = RuntimeLimits {
            request_queue: n, discovery_buffer: n, character_commands: n,
            presenter_updates: n, retained_finished: n,
        };
        let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
            GenerationPreset::new(initial), generator, limits, "127.0.0.1:0".parse().unwrap(),
        )).await.unwrap();
        let reply = || app.presenter().chat.reply(ACTOR, "synthetic input".into()).unwrap();
        let actor = CharacterApi::get(ACTOR).unwrap();
        let before = actor.state().await.unwrap().accepted_replies;

        let prior = PresetApi::create(preset("previous")).unwrap();
        let target = PresetApi::create(preset(&selection.model_id)).unwrap();
        let missing = PresetApi::create(preset("absent")).unwrap();
        let revision = active(&app, PresetId(0));
        let old_rev = PresetApi::select_active(Some(revision), Some(prior)).unwrap();
        let first = reply();
        call(&mut rx, "previous").await.send(Ok(StructuredResponse::spoken("before"))).unwrap();
        success(&first, "before").await;

        let mut absent = selection.clone();
        absent.model_id = "absent".into();
        assert!(matches!(native.activate(&absent).await, Err(NativeControllerError::NotFound)));
        assert!(native.status().await.unwrap().is_none());
        assert_eq!(active(&app, prior), old_rev);

        // Fault injection: a previously selected reference is no longer installed.
        PresetApi::select_active(Some(old_rev), Some(missing)).unwrap();
        let unavailable = reply();
        let answer = call(&mut rx, &absent.model_id).await;
        assert!(matches!(native.activate(&absent).await, Err(NativeControllerError::NotFound)));
        let failure = GenerationError::Unavailable(ProviderKind::OpenAi);
        answer.send(Err(failure.clone())).unwrap();
        assert!(matches!(finish(&unavailable).await,
            RequestState::Finished(RequestOutcome::TextGenerationFailed(ref e)) if e == &failure));
        assert!(rx.try_recv().is_err());
        assert_eq!(actor.state().await.unwrap().accepted_replies, before + 1);
        let rev = active(&app, missing);
        let restored = PresetApi::select_active(Some(rev), Some(prior)).unwrap();

        let ready = native.activate(&selection).await.unwrap();
        assert_eq!(ready.phase, NativePhase::Ready);
        let local_rev = PresetApi::select_active(Some(restored), Some(target)).unwrap();
        let generating = reply();
        let answer = call(&mut rx, &selection.model_id).await;
        let result = native.infer(serde_json::json!({"input":"fixture"})).await.unwrap();
        assert_eq!(result["sequence"], 1);
        let phrase = format!("worker {}", result["sequence"]);
        answer.send(Ok(StructuredResponse::spoken(phrase.clone()))).unwrap();
        success(&generating, &phrase).await;

        let cancelled = reply();
        let mut held = call(&mut rx, &selection.model_id).await;
        assert_eq!(cancelled.cancel(), CancelResult::Requested);
        assert!(matches!(finish(&cancelled).await, RequestState::Cancelled));
        timeout(WAIT, held.closed()).await.unwrap();
        assert!(held.send(Ok(StructuredResponse::spoken("late"))).is_err());
        assert_eq!(active(&app, target), local_rev);

        // The worker samples the refusal marker once at startup.
        native.deactivate().await.unwrap();
        std::fs::write(package.root.join("packages/native-test/reject-infer"), b"").unwrap();
        let restarted = native.activate(&selection).await.unwrap();
        assert_ne!(restarted.session_id, ready.session_id);
        assert_eq!(restarted.phase, NativePhase::Ready);
        let exhausted = reply();
        let answer = call(&mut rx, &selection.model_id).await;
        let error = native.infer(serde_json::json!({"input":"fixture"})).await.unwrap_err();
        assert!(matches!(error, NativeControllerError::Process(NativeModelError::Remote {
            operation: "infer", ref detail
        }) if detail == "TensorRT context memory budget exhausted"));
        let failed = native.status().await.unwrap().unwrap();
        assert_eq!(failed.session_id, restarted.session_id);
        assert_eq!(failed.phase, NativePhase::Failed);
        assert_eq!(failed.last_failure, Some(NativeFailure::Worker));
        let rejected = GenerationError::Response("synthetic resource refusal".into());
        answer.send(Err(rejected.clone())).unwrap();
        assert!(matches!(finish(&exhausted).await,
            RequestState::Finished(RequestOutcome::TextGenerationFailed(ref e)) if e == &rejected));
        assert!(rx.try_recv().is_err());
        assert_eq!(actor.state().await.unwrap().accepted_replies, before + 2);
        assert_eq!(active(&app, target), local_rev);
        native.deactivate().await.unwrap();

        // A second editor changes the catalog. An old undo must not overwrite it.
        let mut explicit = preset("explicit-fallback");
        explicit.resilience.fallbacks.push(FallbackPreset { preset_id: prior });
        let control = PresetApi::create(explicit).unwrap();
        assert!(matches!(PresetApi::select_active(Some(local_rev), Some(prior)),
            Err(PresetCatalogError::Conflict { .. })));
        let fresh = active(&app, target);
        let prior_rev = PresetApi::select_active(Some(fresh), Some(prior)).unwrap();
        let again = reply();
        call(&mut rx, "previous").await.send(Ok(StructuredResponse::spoken("after"))).unwrap();
        success(&again, "after").await;

        // Positive control: an explicitly configured fallback really changes the observed model.
        let control_rev = PresetApi::select_active(Some(prior_rev), Some(control)).unwrap();
        let with_fallback = reply();
        call(&mut rx, "explicit-fallback").await.send(Err(failure)).unwrap();
        call(&mut rx, "previous").await.send(Ok(StructuredResponse::spoken("control"))).unwrap();
        success(&with_fallback, "control").await;
        assert_eq!(active(&app, control), control_rev);
        PresetApi::select_active(Some(control_rev), Some(prior)).unwrap();
        active(&app, prior);
        assert_eq!(actor.state().await.unwrap().accepted_replies, before + 4);
        assert!(rx.try_recv().is_err());
        drop(actor);
        app.shutdown().await.unwrap();
    }
}
