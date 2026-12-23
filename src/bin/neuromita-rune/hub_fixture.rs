//! Isolated UI test data. Never used by a live profile or installation command.
use super::{
    hub_state::Hub,
    model_catalog::{Backend, Card, Key, Model, ModelCatalog, Package, Receipt},
};
use neuromita::{
    ai_runtime::{
        AiService, native_model::NativeBackend, native_worker_package::IndexedModelReadiness,
    },
    presentation::ai_hub_catalog::SpeechHubResourceState,
    settings::{InstalledWorkerReference, WorkerInferenceOptions},
};

pub fn fixture() -> Hub {
    let mut cards = Vec::new();
    let mut packages = Vec::new();
    for (id, title, category, version, models, backend, installed) in [
        (
            "f5-tts",
            "F5-TTS",
            "tts",
            "1.0.0",
            vec![
                ("f5_tts_ru", "F5-TTS Russian", "RU"),
                ("f5_tts_cross_lingual", "F5-TTS Cross-Lingual", "MULTI"),
            ],
            NativeBackend::Cuda,
            true,
        ),
        (
            "fish-speech-1.5",
            "Fish Speech 1.5",
            "tts",
            "1.5.0",
            vec![("fish_speech_1_5", "Fish Speech 1.5", "MULTI")],
            NativeBackend::Cuda,
            false,
        ),
        (
            "omnivoice",
            "OmniVoice",
            "tts",
            "1.0.0",
            vec![("omnivoice", "OmniVoice", "MULTI")],
            NativeBackend::Wgpu,
            false,
        ),
        (
            "silero-tts",
            "Silero TTS",
            "tts",
            "1.0.0",
            vec![
                ("v3_en", "Silero v3 English", "EN"),
                ("v5_ru", "Silero v5 Russian", "RU"),
            ],
            NativeBackend::Flex,
            true,
        ),
        (
            "gigaam-v3",
            "GigaAM",
            "asr",
            "1.0.2",
            vec![("gigaam_v4_rnnt", "GigaAM v4 RNNT", "RU")],
            NativeBackend::Cuda,
            true,
        ),
        (
            "whisper",
            "Whisper",
            "asr",
            "1.0.0",
            vec![("whisper_large_v3_turbo", "Whisper Large v3 Turbo", "MULTI")],
            NativeBackend::Cpu,
            true,
        ),
        (
            "semantic",
            "Semantic",
            "rag",
            "1.0.0",
            vec![
                ("embedding", "Embedding", "MULTI"),
                ("reranker", "Reranker", "MULTI"),
            ],
            NativeBackend::Cpu,
            false,
        ),
        (
            "beat-this",
            "Beat This!",
            "else",
            "1.0.0",
            vec![("beat_this", "Beat This!", "")],
            NativeBackend::Cpu,
            false,
        ),
        (
            "rvc-v2",
            "RVC v2",
            "else",
            "2.0.0",
            vec![("rvc_v2", "RVC v2", "")],
            NativeBackend::Cuda,
            true,
        ),
    ] {
        let key = Key {
            package_id: id.into(),
            archive_sha256: "a".repeat(64),
        };
        let preferred = if id == "silero-tts" {
            "v5_ru"
        } else {
            models[0].0
        };
        let models = models
            .into_iter()
            .map(|(model, title, language)| {
                let ready = installed && model == preferred;
                let service = match category {
                    "tts" => AiService::Tts,
                    "asr" => AiService::Asr,
                    "rag" if model == "reranker" => AiService::Reranker,
                    "rag" => AiService::Embedding,
                    _ => AiService::VoiceConversion,
                };
                Model {
                    id: model.into(),
                    title: title.into(),
                    language: language.into(),
                    readiness: IndexedModelReadiness {
                        available: true,
                        package_installed: installed,
                        weights_ready: ready,
                        execution_configured: ready,
                        execution_suggested: !ready,
                        dependencies_ready: true,
                        selectable: ready,
                        selected: ready && id == "f5-tts",
                        worker_ready: ready && id == "f5-tts",
                        diagnostics: vec![],
                    },
                    receipts: if ready {
                        vec![Receipt {
                            reference: InstalledWorkerReference {
                                model_id: model.into(),
                                package_id: id.into(),
                            },
                            service,
                            selectable: true,
                            selected: id == "f5-tts",
                            ready: id == "f5-tts",
                            rvc_available: category == "tts",
                            rvc_required: false,
                            rvc_enabled: false,
                        }]
                    } else {
                        vec![]
                    },
                    execution: ready.then_some((
                        backend,
                        matches!(backend, NativeBackend::Cuda | NativeBackend::Wgpu)
                            .then(|| "fixture-gpu".into()),
                        true,
                    )),
                    inference: WorkerInferenceOptions::default(),
                    artifacts: vec![],
                    automatic_download: true,
                }
            })
            .collect();
        let gpu = matches!(backend, NativeBackend::Cuda | NativeBackend::Wgpu);
        let backends = if gpu {
            let adapters = vec![
                ("fixture-gpu".into(), "NVIDIA GeForce RTX 4060".into()),
                ("fixture-gpu2".into(), "NVIDIA GeForce RTX 3060".into()),
            ];
            [NativeBackend::Cuda, NativeBackend::Wgpu, NativeBackend::Trt].into_iter().map(|id| Backend {
                id, gpu: true, available: true, adapters: adapters.clone(),
                missing: (id == NativeBackend::Trt).then_some(neuromita::ai_runtime::native_worker_package::WorkerBackendDependency::TensorRtRtx),
                errors: vec![],
            }).collect()
        } else {
            vec![Backend {
                id: backend,
                gpu: false,
                available: true,
                adapters: vec![],
                missing: None,
                errors: vec![],
            }]
        };
        cards.push(Card {
            key: Some(key.clone()),
            id: id.into(),
            category: category.into(),
            title: title.into(),
            status: if installed {
                SpeechHubResourceState::PackageAndAssets
            } else {
                SpeechHubResourceState::Discovered
            },
            ready: id == "f5-tts",
            selected: id == "f5-tts",
            dependency: None,
            issue: None,
            version: Some(version.into()),
            bytes: Some(24 * 1024 * 1024),
            update_available: false,
        });
        packages.push(Package {
            key,
            title: title.into(),
            version: version.into(),
            verified: installed,
            supported: true,
            bytes: 1024 * 1024 * 24,
            rvc_available: true,
            allows_recipe_model_selection: id != "rvc-v2",
            preferred_model: Some(preferred.into()),
            preferred_backend: Some(backend),
            models,
            backends,
        });
    }
    for (id, title, dependency, installed) in [
        (
            "cuda-runtime",
            "CUDA Runtime",
            neuromita::ai_runtime::native_worker_package::WorkerBackendDependency::CudaRuntime,
            true,
        ),
        (
            "tensorrt-rtx",
            "TensorRT-RTX",
            neuromita::ai_runtime::native_worker_package::WorkerBackendDependency::TensorRtRtx,
            false,
        ),
    ] {
        cards.push(Card {
            key: None,
            id: id.into(),
            category: "core".into(),
            title: title.into(),
            status: if installed {
                SpeechHubResourceState::PackageAndAssets
            } else {
                SpeechHubResourceState::Discovered
            },
            ready: installed,
            selected: false,
            dependency: Some(dependency),
            issue: None,
            version: None,
            bytes: None,
            update_available: false,
        });
    }
    Hub::with_fixture_catalog(ModelCatalog::fixture(cards, packages))
}
