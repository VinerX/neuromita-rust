//! Exercise the actual desktop catalog without linking a renderer.
#[allow(dead_code, unused_imports)]
#[path = "../src/bin/neuromita-rune/model_catalog/mod.rs"]
mod model_catalog;

use model_catalog::{Backend, Key, Model, ModelCatalog, Package, Receipt};
use neuromita::{
    ai_runtime::{
        AiService,
        native_model::NativeBackend,
        native_worker_package::{
            IndexedCatalog, IndexedModelReadiness, WorkerBackendDependency, WorkerPackage,
        },
        voice_set::{VoiceSetInventory, VoiceSetReference, VoiceSetSummary},
    },
    presentation::ai_hub_catalog::worker_label,
    settings::{InstalledWorkerReference, SpeechModelReference},
};

fn package(id: &str, model: &str, service: AiService) -> Package {
    Package {
        key: Key {
            package_id: id.into(),
            archive_sha256: "a".repeat(64),
        },
        title: id.into(),
        version: "1".into(),
        verified: true,
        supported: true,
        bytes: 42,
        rvc_available: false,
        allows_recipe_model_selection: false,
        preferred_model: Some(model.into()),
        preferred_backend: Some(NativeBackend::Cpu),
        models: vec![Model {
            id: model.into(),
            title: model.into(),
            language: "ru".into(),
            readiness: IndexedModelReadiness {
                available: true,
                package_installed: true,
                weights_ready: true,
                execution_configured: true,
                execution_suggested: false,
                dependencies_ready: true,
                selectable: true,
                selected: false,
                worker_ready: true,
                diagnostics: vec![],
            },
            receipts: vec![Receipt {
                reference: InstalledWorkerReference {
                    model_id: model.into(),
                    package_id: id.into(),
                },
                service,
                selectable: true,
                selected: false,
                ready: true,
                rvc_available: false,
                rvc_required: false,
                rvc_enabled: false,
            }],
            execution: Some((NativeBackend::Cpu, None, true)),
            inference: Default::default(),
            artifacts: vec![],
            automatic_download: true,
        }],
        backends: vec![Backend {
            id: NativeBackend::Cpu,
            gpu: false,
            available: true,
            adapters: vec![],
            missing: None,
            errors: vec![],
        }],
    }
}

fn card(key: &Key) -> model_catalog::Card {
    model_catalog::Card {
        key: Some(key.clone()),
        id: "shared-model".into(),
        category: "asr".into(),
        title: key.package_id.clone(),
        status: neuromita::presentation::ai_hub_catalog::SpeechHubResourceState::Discovered,
        ready: true,
        selected: false,
        dependency: None,
        issue: None,
        version: None,
        bytes: None,
        update_available: false,
    }
}

fn published_workers() -> Vec<WorkerPackage> {
    #[derive(serde::Deserialize)]
    struct Index {
        packages: Vec<WorkerPackage>,
    }

    serde_json::from_str::<Index>(include_str!(
        "../resources/native-workers/staged-release-index.json"
    ))
    .unwrap()
    .packages
}

#[test]
fn hub_titles_follow_the_exact_archive_even_before_discovery() {
    let mut pending = published_workers()
        .into_iter()
        .find(|p| p.package_id == "rvc-v2")
        .unwrap();
    let mut catalog = ModelCatalog::default();
    let expected = worker_label(&pending.package_id).0.to_owned();
    assert_eq!(catalog.recipe_package_title(&pending), expected);

    catalog.replace_catalog(&IndexedCatalog {
        discovered: vec![pending.clone()],
        ..Default::default()
    });
    let card = catalog
        .fixture_cards_mut()
        .iter_mut()
        .find(|c| c.id == pending.package_id)
        .unwrap();
    card.title = "Renamed conversion package".into();
    let key = card.key.clone().unwrap();
    assert_eq!(catalog.package_title(&key), "Renamed conversion package");
    assert_eq!(
        catalog.recipe_package_title(&pending),
        catalog.package_title(&key)
    );

    pending.archive.sha256 = "b".repeat(64);
    assert_eq!(catalog.recipe_package_title(&pending), expected);
    pending.package_id = "future-worker".into();
    assert_eq!(catalog.recipe_package_title(&pending), "future-worker");
}

#[test]
fn hub_installed_conversion_uses_selectable_service_receipts_without_guessing() {
    let unrelated = package("rvc-v2", "voice", AiService::Tts);
    let mut converter = package("new-engine", "voice", AiService::VoiceConversion);
    converter.title = "Catalog conversion title".into();
    converter.models[0].receipts[0].selectable = false;
    let mut catalog = ModelCatalog::fixture(vec![], vec![unrelated, converter]);
    assert_eq!(catalog.installed_voice_conversion_title(), None);

    let converter = &mut catalog.fixture_packages_mut()[1];
    converter.models[0].receipts[0].selectable = true;
    let duplicate = converter.models[0].receipts[0].clone();
    converter.models[0].receipts.push(duplicate);
    assert_eq!(
        catalog.installed_voice_conversion_title(),
        Some("Catalog conversion title")
    );

    catalog.fixture_packages_mut().push(package(
        "other-engine",
        "voice",
        AiService::VoiceConversion,
    ));
    assert_eq!(catalog.installed_voice_conversion_title(), None);
}

#[test]
fn hub_languages_preserve_order_skip_duplicates_and_collapse_multilingual() {
    let mut worker = package("new-engine", "voice", AiService::Tts);
    let model = worker.models[0].clone();
    worker.models = ["fr", "", "ru", "fr"]
        .into_iter()
        .map(|language| Model {
            language: language.into(),
            ..model.clone()
        })
        .collect();
    assert_eq!(worker.catalog_languages(), ["fr", "ru"]);
    worker.models[1].language = "MULTI".into();
    assert_eq!(worker.catalog_languages(), ["MULTI"]);
}

#[test]
fn hub_widgets_do_not_embed_published_worker_ids_or_titles() {
    let workers = published_workers();
    assert!(!workers.is_empty());
    for page in [
        include_str!("../src/bin/neuromita-rune/pages/hub.rs"),
        include_str!("../src/bin/neuromita-rune/pages/hub/detail.rs"),
    ] {
        assert!(
            !page.contains("worker_label"),
            "resolve titles in model_catalog"
        );
        for worker in &workers {
            let id = worker.package_id.as_str();
            for value in [id, worker_label(id).0] {
                assert!(
                    !page.contains(&format!("\"{value}\"")),
                    "worker literal in Hub: {value}"
                );
            }
        }
    }
}

#[test]
fn one_catalog_drives_readiness_choices_and_execution_badges() {
    let mut asr = package("gigaam-v3", "shared-model", AiService::Asr);
    let duplicate = asr.models[0].receipts[0].clone();
    asr.models[0].receipts.push(duplicate);
    let tts = package("silero-tts", "shared-model", AiService::Tts);
    let knowledge = package("semantic", "embedding", AiService::Embedding);
    let key = asr.key.clone();
    let selected = SpeechModelReference::rust("shared-model", "gigaam-v3");
    let mut saved = asr.clone();
    saved.models[0].execution = Some((NativeBackend::Cuda, None, true));
    let mut catalog = ModelCatalog::fixture(vec![card(&key)], vec![asr, tts, knowledge]);
    assert!(catalog.speech_available(AiService::Asr, &selected));
    assert!(!catalog.speech_available(AiService::Tts, &selected));
    assert_eq!(catalog.speech_choices(AiService::Asr).len(), 1);
    assert!(catalog.has_selectable_models(AiService::Asr));
    assert!(catalog.has_selectable_models(AiService::Tts));
    assert!(!catalog.has_selectable_models(AiService::Reranker));
    assert_eq!(
        catalog.speech_choices(AiService::Asr)[0].badge.as_deref(),
        Some("CPU")
    );
    assert_eq!(catalog.knowledge_choices(AiService::Embedding).len(), 1);
    assert!(catalog.knowledge_choices(AiService::Reranker).is_empty());
    let stale = Key {
        archive_sha256: "b".repeat(64),
        ..key.clone()
    };
    let mut wrong_archive = saved.clone();
    wrong_archive.key = stale;
    assert!(catalog.replace_package(wrong_archive).is_none());
    assert_eq!(
        catalog.speech_choices(AiService::Asr)[0].badge.as_deref(),
        Some("CPU")
    );
    assert_eq!(catalog.replace_package(saved), Some(key));
    assert_eq!(
        catalog.speech_choices(AiService::Asr)[0].badge.as_deref(),
        Some("CUDA")
    );
    assert_eq!(
        catalog.speech_choices(AiService::Tts)[0].badge.as_deref(),
        Some("CPU")
    );
    assert!(catalog.replace_catalog(&IndexedCatalog::default()));
    assert!(!catalog.speech_available(AiService::Asr, &selected));
    assert!(catalog.speech_choices(AiService::Asr).is_empty());
    assert!(!catalog.has_selectable_models(AiService::Asr));
    assert!(catalog.knowledge_choices(AiService::Embedding).is_empty());
}

#[test]
fn errors_keep_last_observation_and_identical_recovery_is_published_once() {
    let mut catalog = ModelCatalog::default();
    assert!(!catalog.loaded());
    assert!(catalog.catalog_observation().awaiting());
    assert!(catalog.replace_catalog(&IndexedCatalog::default()));
    assert!(catalog.loaded());
    assert!(!catalog.replace_catalog(&IndexedCatalog::default()));
    assert!(catalog.observe_error("offline".into()));
    assert!(!catalog.observe_error("offline".into()));
    assert!(catalog.loaded());
    assert_eq!(catalog.catalog_observation().error(), Some("offline"));
    assert!(catalog.replace_catalog(&IndexedCatalog::default()));
    assert!(catalog.catalog_observation().error().is_none());
    assert!(!catalog.replace_catalog(&IndexedCatalog::default()));
}

#[test]
fn backend_projection_combines_available_receipts_without_a_second_snapshot() {
    let mut first = package("first", "model", AiService::Asr);
    let mut second = package("second", "model", AiService::Tts);
    first.backends[0].id = NativeBackend::Cuda;
    first.backends[0].missing = Some(WorkerBackendDependency::CudaRuntime);
    second.backends[0].id = NativeBackend::Cuda;
    let catalog = ModelCatalog::fixture(vec![], vec![first, second]);
    assert_eq!(catalog.available_backends().get("CUDA"), Some(&true));
}

#[test]
fn voice_inventory_changes_are_independent_of_worker_catalog_and_deduplicated() {
    let inventory = |name: &str| {
        Box::new(VoiceSetInventory {
            installed: vec![VoiceSetSummary {
                identity: VoiceSetReference {
                    id: "voice".into(),
                    revision: "a".repeat(64),
                },
                name: name.into(),
                locale: "ru".into(),
                version: "1".into(),
                catalog_verified: true,
            }],
            ..Default::default()
        })
    };
    let mut catalog =
        ModelCatalog::fixture(vec![], vec![package("gigaam-v3", "asr", AiService::Asr)]);
    assert!(catalog.observe_voice_inventory(Ok(inventory("first"))));
    assert!(!catalog.observe_voice_inventory(Ok(inventory("first"))));
    assert!(catalog.observe_voice_inventory(Ok(inventory("second"))));
    assert_eq!(catalog.voice_choices()[0].title, "second, ru, 1");
    assert!(catalog.observe_voice_inventory(Err("offline".into())));
    assert!(!catalog.observe_voice_inventory(Err("offline".into())));
    assert!(catalog.voice_choices().is_empty());
    assert_eq!(catalog.speech_choices(AiService::Asr).len(), 1);
    assert!(catalog.observe_voice_inventory(Ok(inventory("second"))));
    assert_eq!(catalog.voice_choices().len(), 1);
}

#[test]
fn selection_projection_rejects_retired_options_loading_and_pending() {
    let selected = SpeechModelReference::rust("asr", "gigaam-v3");
    let key = selected.variant_key();
    let mut catalog =
        ModelCatalog::fixture(vec![], vec![package("gigaam-v3", "asr", AiService::Asr)]);
    let projection = catalog.speech_picker(AiService::Asr, Some(selected.clone()), None, false);
    assert!(projection.selected_available);
    assert_eq!(projection.current(), Some(&selected));
    assert_eq!(projection.admitted_reference(&key), Some(&selected));
    assert!(
        catalog
            .speech_picker(AiService::Asr, None, None, true)
            .admitted_reference(&key)
            .is_none()
    );
    let pending = catalog.speech_picker(AiService::Asr, None, Some(selected.clone()), false);
    assert_eq!(pending.current(), Some(&selected));
    assert!(pending.admitted_reference(&key).is_none());
    catalog.replace_catalog(&IndexedCatalog::default());
    catalog.observe_error("offline".into());
    let unavailable = catalog.speech_picker(AiService::Asr, Some(selected.clone()), None, false);
    assert!(unavailable.unavailable);
    assert!(!unavailable.selected_available);
    assert!(unavailable.admitted_reference(&key).is_none());
}

#[allow(dead_code)]
#[path = "../src/bin/neuromita-rune/features/model_operations/mod.rs"]
mod model_operations;

#[test]
fn admitted_execution_origin_updates_only_the_exact_package_projection() {
    use model_operations::{
        HubOperations, ModelOrigin, Pending, PendingOperation, WorkerCompletion,
    };
    use neuromita::ai_runtime::native_worker_weights::WorkerModelRequest;
    let first = package("gigaam-v3", "shared-model", AiService::Asr);
    let second = package("silero-tts", "shared-model", AiService::Tts);
    let request = WorkerModelRequest {
        package_id: first.key.package_id.clone(),
        archive_sha256: first.key.archive_sha256.clone(),
        model_id: "shared-model".into(),
        local_artifacts: Default::default(),
        tensorrt: None,
    };
    let ticket = uuid::Uuid::new_v4();
    let mut operations = HubOperations::default();
    assert!(
        operations.begin(
            PendingOperation::new(
                Pending::Inference,
                ticket,
                Some(ModelOrigin::from_request(&request))
            )
            .unwrap()
        )
    );
    let current = second.key.clone();
    let mut saved = first.clone();
    let key = saved.key.clone();
    saved.models[0].execution = Some((NativeBackend::Cuda, None, true));
    let mut catalog = ModelCatalog::fixture(vec![card(&key), card(&current)], vec![first, second]);
    let receipt = operations
        .take_worker(
            ticket,
            WorkerCompletion::Configuration(&key, "shared-model"),
        )
        .unwrap();
    let origin = receipt.origin().unwrap();
    assert!(!origin.matches_selection(Some(&current), Some("shared-model")));
    assert_eq!(origin.key(), &saved.key);
    assert_eq!(catalog.replace_package(saved), Some(key.clone()));
    assert_eq!(
        catalog.speech_choices(AiService::Asr)[0].badge.as_deref(),
        Some("CUDA")
    );
    assert_eq!(
        catalog.speech_choices(AiService::Tts)[0].badge.as_deref(),
        Some("CPU")
    );
    assert!(
        operations
            .take_worker(
                ticket,
                WorkerCompletion::Configuration(&key, "shared-model")
            )
            .is_none()
    );
}
