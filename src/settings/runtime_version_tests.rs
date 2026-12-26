use super::*;
use crate::ai_contract::{
    AiService::{Asr, Tts},
    NativeBackend, PciAddress, VoiceSetReference,
};

async fn settings() -> SettingsLifecycle {
    SettingsLifecycle::prepare(SettingsConfig {
        source: SettingsSource::initial(AppSettings::initial_profile()),
        repository: Arc::new(MemorySettingsRepository::new()),
    })
    .await
    .unwrap()
}

fn gpu(bus: u8) -> WorkerExecutionPreference {
    WorkerExecutionPreference {
        backend: NativeBackend::Cuda,
        gpu: Some(WorkerGpuIdentity {
            pci_address: PciAddress {
                domain: 0,
                bus,
                device: 0,
                function: 0,
            },
            vendor_id: 0x10de,
            device_id: 0x2684,
        }),
    }
}

fn save(
    owner: &SettingsOwner,
    revision: u64,
    package: &str,
    model: &str,
    bus: u8,
) -> Result<(), SettingsError> {
    owner.commit_worker_configuration(
        revision,
        package,
        model,
        Some(gpu(bus)),
        vec![WorkerInferenceEdit::Parameter(
            InferenceParameter::Steps,
            20,
        )],
        WorkerConversionCommit::default(),
    )
}

#[tokio::test]
async fn asr_device_epoch_ignores_unrelated_revisions_and_detects_coalesced_switches() {
    let lifecycle = settings().await;
    let owner = lifecycle.owner();
    let mut devices = owner.observe_asr_device();
    let initial = devices.borrow_and_update().clone();
    assert_eq!(initial.epoch, 0);
    owner
        .edit::<InterfaceSettings>(|s| s.language = Language::English)
        .unwrap();
    owner
        .edit::<SpeechSettings>(|s| s.asr.pause_while_speaking = !s.asr.pause_while_speaking)
        .unwrap();
    owner
        .commit_speech_selection_since(
            0,
            Asr,
            Some(SpeechModelReference::rust("fixture", "gigaam-v3")),
            None,
        )
        .unwrap();
    owner.request_save().unwrap();
    lifecycle.persist().await.unwrap();
    assert!(!devices.has_changed().unwrap());
    assert_eq!(*devices.borrow(), initial);

    owner
        .edit::<SpeechSettings>(|s| {
            s.asr.audio_backend = "pulse".into();
            s.asr.device_id = "fixture".into();
        })
        .unwrap();
    let selected = devices.borrow_and_update().clone();
    assert_eq!(selected.epoch, 1);
    assert_eq!(selected.audio_backend, "pulse");
    assert_eq!(selected.device_id, "fixture");
    for id in ["other", "fixture"] {
        owner
            .edit::<SpeechSettings>(|s| s.asr.device_id = id.into())
            .unwrap();
    }
    let returned = devices.borrow_and_update().clone();
    assert_eq!(returned.device_id, selected.device_id);
    assert_eq!(returned.epoch, selected.epoch + 2);
    owner
        .edit::<SpeechSettings>(|s| s.asr.audio_backend = "alsa".into())
        .unwrap();
    assert_eq!(devices.borrow_and_update().epoch, 4);
    owner
        .edit::<SpeechSettings>(|s| s.asr.audio_backend = "alsa".into())
        .unwrap();
    assert!(
        owner
            .edit::<SpeechSettings>(|s| s.asr.device_id = "x".repeat(513))
            .is_err()
    );
    assert!(!devices.has_changed().unwrap());
    owner.close();
    assert!(devices.has_changed().unwrap());
    assert!(devices.borrow().closed);
    assert_eq!(devices.borrow().epoch, 4);
}

#[tokio::test]
async fn execution_and_inference_only_commits_share_the_target_version() {
    let lifecycle = settings().await;
    let owner = lifecycle.owner();
    let execution = |revision, bus| {
        owner.commit_worker_configuration(
            revision,
            "f5-tts",
            "voice",
            Some(gpu(bus)),
            vec![],
            WorkerConversionCommit::default(),
        )
    };
    let inference = |revision, steps| {
        owner.commit_worker_configuration(
            revision,
            "f5-tts",
            "voice",
            None,
            vec![WorkerInferenceEdit::Parameter(
                InferenceParameter::Steps,
                steps,
            )],
            WorkerConversionCommit::default(),
        )
    };
    let start = owner.snapshot_all().unwrap().revision;
    owner
        .edit::<InterfaceSettings>(|s| s.language = Language::English)
        .unwrap();
    execution(start, 1).unwrap();
    assert!(matches!(
        inference(start, 25),
        Err(SettingsError::Conflict { .. })
    ));
    let ready = owner.snapshot_all().unwrap().revision;
    save(&owner, ready, "f5-tts", "another", 3).unwrap();
    inference(ready, 16).unwrap();
    assert!(matches!(
        execution(ready, 2),
        Err(SettingsError::Conflict { .. })
    ));
    let current = owner.snapshot_all().unwrap();
    assert_eq!(current.values.interface.language, Language::English);
    assert_eq!(
        current.values.native_workers.for_package("f5-tts").unwrap()["voice"],
        gpu(1)
    );
    assert_eq!(
        current
            .values
            .worker_inference
            .options("f5-tts", "voice")
            .value(InferenceParameter::Steps),
        16
    );
}

#[tokio::test]
async fn rvc_revalidation_detects_engine_and_gpu_aba_even_for_an_unchanged_choice() {
    let lifecycle = settings().await;
    let owner = lifecycle.owner();
    let engine = |id: &str| InstalledWorkerReference {
        model_id: id.into(),
        package_id: "rvc-v2".into(),
    };
    let first = engine("first");
    let second = engine("second");
    let revision = || owner.snapshot_all().unwrap().revision;
    let start = revision();
    owner
        .edit::<InterfaceSettings>(|s| s.language = Language::English)
        .unwrap();
    owner
        .edit::<SpeechSettings>(|s| s.asr.device_id = "fixture".into())
        .unwrap();
    owner
        .commit_rvc_selection(start, None, &first, Some(gpu(1)))
        .unwrap();
    let selected = revision();
    owner
        .commit_rvc_selection(selected, None, &first, None)
        .unwrap();
    assert_eq!(revision(), selected);
    owner
        .commit_rvc_selection(selected, None, &second, None)
        .unwrap();
    owner
        .commit_rvc_selection(revision(), None, &first, None)
        .unwrap();
    assert!(matches!(
        owner.commit_rvc_selection(selected, None, &first, None),
        Err(SettingsError::Conflict { .. })
    ));
    let restored = revision();
    for bus in [2, 1] {
        owner
            .edit::<NativeWorkerSettings>(|s| {
                s.set(first.package_id.clone(), first.model_id.clone(), gpu(bus))
            })
            .unwrap();
    }
    assert!(matches!(
        owner.commit_rvc_selection(restored, None, &first, None),
        Err(SettingsError::Conflict { .. })
    ));
    assert_eq!(revision(), restored + 2);
}

#[tokio::test]
async fn knowledge_commit_fences_embedding_reranker_and_selection_aba_independently() {
    let lifecycle = settings().await;
    let owner = lifecycle.owner();
    let model = |id: &str| InstalledWorkerReference {
        package_id: "semantic".into(),
        model_id: id.into(),
    };
    let selection = NativeKnowledgeSelection {
        embedding: model("embedding"),
        cache_entries: 128,
        fusion: crate::retrieval_contract::FusionMode::VectorOnly,
        reranker: Some(NativeRerankerSelection {
            model: model("reranker"),
            weight_per_mille: 500,
            limit: 8,
        }),
    };
    let revision = || owner.snapshot_all().unwrap().revision;
    for id in ["embedding", "reranker"] {
        let before = revision();
        owner
            .check_knowledge_selection(before, Some(&selection))
            .unwrap();
        owner
            .edit::<NativeWorkerSettings>(|s| s.set("semantic".into(), id.into(), gpu(1)))
            .unwrap();
        assert!(matches!(
            owner.commit_native_knowledge(before, Some(&selection)),
            Err(SettingsError::Conflict { .. })
        ));
        assert!(
            owner
                .snapshot_all()
                .unwrap()
                .values
                .native_knowledge
                .0
                .is_none()
        );
    }
    let before = revision();
    owner
        .edit::<InterfaceSettings>(|s| s.language = Language::English)
        .unwrap();
    save(&owner, before, "f5-tts", "embedding", 2).unwrap();
    owner
        .commit_native_knowledge(before, Some(&selection))
        .unwrap();
    let selected = revision();
    owner.commit_native_knowledge(selected, None).unwrap();
    owner
        .commit_native_knowledge(revision(), Some(&selection))
        .unwrap();
    assert!(matches!(
        owner.check_knowledge_selection(selected, None),
        Err(SettingsError::Conflict { .. })
    ));
    assert!(matches!(
        owner.commit_native_knowledge(selected, None),
        Err(SettingsError::Conflict { .. })
    ));
    let current = owner.snapshot_all().unwrap();
    assert_eq!(current.values.native_knowledge.0, Some(selection));
    assert_eq!(current.values.interface.language, Language::English);
}

#[tokio::test]
async fn gpu_and_inference_merge_across_language_packages_and_models() {
    let lifecycle = settings().await;
    let owner = lifecycle.owner();
    let revision = owner.snapshot_all().unwrap().revision;
    owner
        .edit::<InterfaceSettings>(|s| s.language = Language::English)
        .unwrap();
    save(&owner, revision, "omnivoice", "shared", 1).unwrap();
    save(&owner, revision, "f5-tts", "other", 2).unwrap();
    save(&owner, revision, "f5-tts", "shared", 3).unwrap();
    lifecycle.persist().await.unwrap();
    let saved = lifecycle.repository.load().unwrap();
    assert_eq!(saved.revision, revision + 4);
    assert_eq!(saved.settings.interface.language, Language::English);
    for (package, model, bus) in [
        ("omnivoice", "shared", 1),
        ("f5-tts", "other", 2),
        ("f5-tts", "shared", 3),
    ] {
        assert_eq!(
            saved
                .settings
                .native_workers
                .for_package(package)
                .unwrap()
                .get(model),
            Some(&gpu(bus))
        );
        assert_eq!(
            saved
                .settings
                .worker_inference
                .options(package, model)
                .value(InferenceParameter::Steps),
            20
        );
    }
}

#[tokio::test]
async fn gpu_aba_and_removal_fence_selection_and_entire_worker_draft() {
    let lifecycle = settings().await;
    let owner = lifecycle.owner();
    let target = SpeechModelReference::rust("shared", "f5-tts");
    let empty = owner.snapshot::<NativeWorkerSettings>().unwrap();
    let bind = |bus| {
        owner
            .edit::<NativeWorkerSettings>(|s| s.set("f5-tts".into(), "shared".into(), gpu(bus)))
            .unwrap()
    };
    let first = bind(1);
    bind(2);
    let restored = bind(1);
    assert_eq!(first.value, restored.value);
    assert!(matches!(
        owner.commit_speech_selection_since(first.revision, Tts, Some(target.clone()), None),
        Err(SettingsError::Conflict { .. })
    ));
    assert!(matches!(
        save(&owner, first.revision, "f5-tts", "shared", 3),
        Err(SettingsError::Conflict { .. })
    ));
    let removed = owner.replace(restored.revision, empty.value).unwrap();
    assert!(matches!(
        owner.commit_speech_selection_since(
            empty.revision,
            Tts,
            Some(target),
            Some(("f5-tts".into(), gpu(3)))
        ),
        Err(SettingsError::Conflict { .. })
    ));
    let snapshot = owner.snapshot_all().unwrap();
    assert_eq!(snapshot.revision, removed.revision);
    assert_eq!(
        snapshot.values.worker_inference,
        WorkerInferenceSettings::default()
    );
    assert_eq!(
        snapshot.values.native_workers,
        NativeWorkerSettings::default()
    );
    assert!(snapshot.values.speech.tts_model.is_none());
}

#[tokio::test]
async fn active_model_aba_blocks_gpu_voice_and_conversion_but_not_other_services() {
    let lifecycle = settings().await;
    let owner = lifecycle.owner();
    let target = SpeechModelReference::rust("shared", "f5-tts");
    let other = SpeechModelReference::rust("shared", "omnivoice");
    let start = owner.snapshot_all().unwrap().revision;
    owner
        .commit_speech_selection_since(start, Tts, Some(target.clone()), None)
        .unwrap();
    let base = owner.snapshot_all().unwrap().revision;
    owner
        .edit::<InterfaceSettings>(|s| s.language = Language::English)
        .unwrap();
    owner
        .commit_speech_selection_since(base, Tts, Some(other.clone()), None)
        .unwrap();
    owner
        .commit_speech_selection_since(
            owner.snapshot_all().unwrap().revision,
            Tts,
            Some(target.clone()),
            None,
        )
        .unwrap();
    assert!(matches!(
        save(&owner, base, "f5-tts", "shared", 1),
        Err(SettingsError::Conflict { .. })
    ));
    assert!(matches!(
        owner.commit_tts_conversion(base, &target, true),
        Err(SettingsError::Conflict { .. })
    ));
    assert!(matches!(
        owner.commit_voice_set(base, None),
        Err(SettingsError::Conflict { .. })
    ));
    assert!(matches!(
        owner.commit_speech_selection_since(base, Tts, Some(other), None),
        Err(SettingsError::Conflict { .. })
    ));
    let asr = SpeechModelReference::rust("shared", "gigaam-v3");
    owner
        .commit_speech_selection_since(
            base,
            Asr,
            Some(asr.clone()),
            Some(("gigaam-v3".into(), gpu(2))),
        )
        .unwrap();
    let current = owner.snapshot_all().unwrap();
    assert_eq!(current.values.speech.asr_model, Some(asr));
    assert_eq!(current.values.speech.tts_model, Some(target));
    assert_eq!(current.values.interface.language, Language::English);
    assert!(
        current
            .values
            .native_workers
            .for_package("f5-tts")
            .is_none()
    );
}

#[tokio::test]
async fn voice_set_revision_and_rvc_gpu_fence_only_dependent_edits() {
    let lifecycle = settings().await;
    let owner = lifecycle.owner();
    let model = SpeechModelReference::rust("shared", "f5-tts");
    let base = owner.snapshot_all().unwrap().revision;
    owner
        .commit_speech_selection_since(base, Tts, Some(model.clone()), None)
        .unwrap();
    let revision = owner.snapshot_all().unwrap().revision;
    let voices = |pin: &str| {
        Some(VoiceSetReference {
            id: "primary".into(),
            revision: pin.repeat(64),
        })
    };
    owner.commit_voice_set(revision, voices("a")).unwrap();
    let selected = owner.snapshot_all().unwrap().revision;
    owner.commit_voice_set(selected, voices("b")).unwrap();
    owner
        .commit_voice_set(owner.snapshot_all().unwrap().revision, voices("a"))
        .unwrap();
    assert!(matches!(
        owner.commit_voice_set(selected, None),
        Err(SettingsError::Conflict { .. })
    ));
    let engine = InstalledWorkerReference {
        model_id: "rvc_v2".into(),
        package_id: "rvc-v2".into(),
    };
    owner
        .edit::<NativeWorkerSettings>(|s| {
            s.set(engine.package_id.clone(), engine.model_id.clone(), gpu(1))
        })
        .unwrap();
    let conversion = WorkerConversionCommit {
        edits: vec![WorkerVoiceConversionEdit {
            model: model.clone(),
            enabled: true,
        }],
        rvc_selection: Some((engine, Some(gpu(2)))),
    };
    assert!(matches!(
        owner.commit_worker_configuration(
            revision,
            "f5-tts",
            "shared",
            Some(gpu(3)),
            vec![],
            conversion
        ),
        Err(SettingsError::Conflict { .. })
    ));
    save(&owner, revision, "f5-tts", "shared", 3).unwrap();
    let snapshot = owner.snapshot_all().unwrap();
    assert!(!snapshot.values.speech.rvc_enabled_for(&model));
    assert_eq!(snapshot.values.speech.voice_set, voices("a"));
    assert_eq!(
        snapshot
            .values
            .native_workers
            .for_package("rvc-v2")
            .unwrap()
            .get("rvc_v2"),
        Some(&gpu(1))
    );
}
