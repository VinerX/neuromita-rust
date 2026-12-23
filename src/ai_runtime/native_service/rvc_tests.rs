use super::*;
use crate::{
    ai_runtime::{
        native_https::DownloadStage,
        native_model::{NativeModelLaunch, NativeModelProcess, VendorWorkerContract},
        native_speech::RoutedSpeechVoice,
        native_worker_rvc::RvcSession,
        voice_set::{self, VoiceSet, VoiceSetReference},
    },
    character::CharacterId,
    settings::{
        MemorySettingsRepository, SettingsConfig, SettingsLifecycle, SettingsSource,
        SpeechModelReference, SpeechSettings, TtsBackend, Volume,
    },
    voice::{UnavailableVoiceProvider, VoiceOptions, VoiceProvider},
};
use serde_json::json;
use std::{ffi::OsString, fs};

struct FixtureRoot(PathBuf);
impl Drop for FixtureRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

async fn receipt(root: &Path, family: &str, model: &str, service: &str) -> String {
    let package = native_worker_package::bundled_index()
        .unwrap()
        .into_iter()
        .find(|package| package.package_id == family)
        .unwrap();
    let record = InstalledWorkerResource::new(
        package.clone(),
        WorkerModelRequest {
            package_id: family.into(),
            archive_sha256: package.archive.sha256.clone(),
            model_id: model.into(),
            local_artifacts: Default::default(),
            tensorrt: None,
        },
        Some(service),
    );
    if !package.is_active(root) {
        let slot = package.worker_dir(root).unwrap();
        fs::create_dir_all(&slot).unwrap();
        worker_store::write_descriptor(&slot, &package).unwrap();
    }
    let weights = WorkerWeightsPlan {
        model_id: model.into(),
        source_revision: package.source_revision.clone(),
        launch_arguments: Vec::new(),
        downloads: Vec::new(),
    };
    let (progress, _events) = tokio::sync::mpsc::unbounded_channel();
    record
        .install(
            root,
            weights,
            &Default::default(),
            &CancellationToken::new(),
            &progress,
        )
        .await
        .unwrap();
    family.to_owned()
}

fn create_voice_set(root: &Path) -> VoiceSetReference {
    let wav = [
        b"RIFF".as_slice(),
        &[38, 0, 0, 0],
        b"WAVEfmt ",
        &[
            16, 0, 0, 0, 1, 0, 1, 0, 192, 93, 0, 0, 128, 187, 0, 0, 2, 0, 16, 0,
        ],
        b"data",
        &[2, 0, 0, 0, 1, 0],
    ]
    .concat();
    let resources = [
        ("reference.wav", wav.as_slice()),
        ("reference.txt", b"fixture transcript".as_slice()),
        ("crazy.pth", b"crazy".as_slice()),
        ("crazy.index", b"index".as_slice()),
        ("kind.pth", b"kind".as_slice()),
        ("reject.pth", b"reject".as_slice()),
    ];
    let file = |name: &str| {
        let bytes = resources.iter().find(|(path, _)| *path == name).unwrap().1;
        json!({"path":name,"size_bytes":bytes.len(),"sha256":voice_set::digest(bytes)})
    };
    let reference = json!({"audio":file("reference.wav"),"transcript":file("reference.txt")});
    let characters = [("Crazy","crazy.pth",Some("crazy.index")), ("Kind","kind.pth",None), ("Cappie","reject.pth",None)].map(|(character,voice,index)| json!({"character":character,"short_reference":reference,"long_reference":reference,"rvc_v2":{"checkpoint":file(voice),"index":index.map(file)}}));
    let manifest = serde_json::to_vec(&json!({"schema_version":1,"id":"rvc-fixture","version":"1","name":"fixture","locale":"ru","authors":["fixture"],"license":"test","characters":characters})).unwrap();
    let identity = VoiceSetReference {
        id: "rvc-fixture".into(),
        revision: voice_set::digest(&manifest),
    };
    let dir = root.join(&identity.id).join(&identity.revision);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("manifest.json"), manifest).unwrap();
    for (name, bytes) in resources {
        fs::write(dir.join(name), bytes).unwrap();
    }
    identity
}

async fn worker(
    root: &Path,
    exe: &Path,
    family: &str,
    model: &str,
    contract: VendorWorkerContract,
) -> IndexedWorkerSession {
    let dirs = DownloadStage::new(root, "fixture").unwrap();
    let launch = NativeModelLaunch {
        model_id: model.into(),
        executable: exe.into(),
        executable_sha256: ring::digest::digest(&ring::digest::SHA256, &fs::read(exe).unwrap())
            .as_ref()
            .try_into()
            .unwrap(),
        model_directory: root.into(),
        runtime_directory: root.into(),
        backend: NativeBackend::Cpu,
        request_timeout: Duration::from_secs(3),
        speech_contract_version: None,
        speech_capabilities: vec![],
    };
    let args = vec![
        OsString::from("--family"),
        family.into(),
        "--input-dir".into(),
        dirs.package.clone().into_os_string(),
        "--output-dir".into(),
        dirs.runtime.clone().into_os_string(),
        "--log".into(),
        root.join(format!("{family}.log")).into_os_string(),
    ];
    let mut process = NativeModelProcess::start_vendor(
        launch,
        args,
        contract,
        (family != "rvc-v2").then_some("tts"),
    )
    .await
    .unwrap();
    process.load().await.unwrap();
    process.warmup().await.unwrap();
    process.refresh().await.unwrap();
    IndexedWorkerSession::fixture(process, dirs)
}

#[tokio::test]
async fn explicit_worker_stop_rejects_replaced_session_generation() {
    let root = FixtureRoot(
        std::env::temp_dir().join(format!("worker-stop-generation-{}", Uuid::new_v4())),
    );
    fs::create_dir_all(&root.0).unwrap();
    let exe = root.0.join("worker");
    assert!(
        std::process::Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
            .args([
                "--edition=2024",
                concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/native_rvc_protocol_worker.rs"
                ),
                "-o"
            ])
            .arg(&exe)
            .status()
            .unwrap()
            .success()
    );
    let family = receipt(
        &root.0.join("AIData/WorkerPackages"),
        "silero-tts",
        "fixture",
        "tts",
    )
    .await;
    let reference = InstalledWorkerReference {
        model_id: "fixture".into(),
        package_id: family.clone(),
    };
    let registry = ServiceWorkerRegistry::new();
    let native = AiHubNativeService::with_registry(root.0.clone(), registry.clone());
    let expected = ServiceModel {
        service: AiService::Tts,
        model: SpeechModelReference::rust("fixture", &family),
    };
    let mut previous = None;
    for _ in 0..2 {
        let session = Arc::new(IndexedSpeechSession::new(
            worker(
                &root.0,
                &exe,
                &family,
                "fixture",
                VendorWorkerContract::Silero,
            )
            .await,
            NativeRevisionChoice {
                model_id: "fixture".into(),
                manifest_sha256: [0xa; 32],
                backend: NativeBackend::Cpu,
            },
            family.clone(),
            registry.claim(expected.clone()).unwrap(),
        ));
        let generation = session
            .snapshot(NativeSpeechKind::Tts)
            .worker
            .unwrap()
            .session_id;
        native
            .state
            .lock()
            .await
            .indexed_speech
            .insert(NativeSpeechKind::Tts, session.clone());
        let foreign = previous.unwrap_or_else(Uuid::new_v4);
        assert_ne!(generation, foreign);
        assert!(
            native
                .stop_service_worker(AiService::Tts, &reference, foreign)
                .await
                .is_err()
        );
        assert!(Arc::ptr_eq(
            native
                .state
                .lock()
                .await
                .indexed_speech
                .get(&NativeSpeechKind::Tts)
                .unwrap(),
            &session
        ));
        assert_eq!(
            session
                .snapshot(NativeSpeechKind::Tts)
                .worker
                .unwrap()
                .phase,
            NativePhase::Ready
        );
        native
            .stop_service_worker(AiService::Tts, &reference, generation)
            .await
            .unwrap();
        assert!(
            native
                .state
                .lock()
                .await
                .indexed_speech
                .get(&NativeSpeechKind::Tts)
                .is_none()
        );
        assert!(
            native
                .stop_service_worker(AiService::Tts, &reference, generation)
                .await
                .is_err()
        );
        drop(session);
        previous = Some(generation);
    }
    native.shutdown().await;
}

#[tokio::test]
async fn cancelled_update_waiting_for_inference_keeps_running_worker() {
    let root =
        FixtureRoot(std::env::temp_dir().join(format!("worker-update-cancel-{}", Uuid::new_v4())));
    fs::create_dir_all(&root.0).unwrap();
    let exe = root.0.join("worker");
    assert!(
        std::process::Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
            .args([
                "--edition=2024",
                concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/native_rvc_protocol_worker.rs"
                ),
                "-o"
            ])
            .arg(&exe)
            .status()
            .unwrap()
            .success()
    );
    let packages = root.0.join("AIData/WorkerPackages");
    let family = receipt(&packages, "silero-tts", "fixture", "tts").await;
    let old = worker_store::active_package(&packages, &family)
        .unwrap()
        .unwrap();
    let mut next = old.clone();
    next.package_version = "999.0.0".into();
    next.archive.sha256 = "a".repeat(64);
    next.archive.path = format!(
        "{}_v{}_win_x86_64.zip",
        next.package_id, next.package_version
    );
    let candidate = worker_store::candidate(&packages, &family).unwrap();
    fs::create_dir_all(&candidate).unwrap();
    worker_store::write_descriptor(&candidate, &next).unwrap();
    let records = InstalledWorkerResource::models_for_package(&packages, &old).unwrap();
    let registry = ServiceWorkerRegistry::new();
    let native = AiHubNativeService::with_registry(root.0.clone(), registry.clone());
    // Startup recovery discards unfinished staging. Recreate the verified test
    // candidate as a post-preflight publication fixture, not a publisher ZIP.
    fs::create_dir_all(&candidate).unwrap();
    if !candidate.join("package.json").exists() {
        worker_store::write_descriptor(&candidate, &next).unwrap();
    }
    let expected = ServiceModel {
        service: AiService::Tts,
        model: SpeechModelReference::rust("fixture", &family),
    };
    let claim = registry.claim(expected.clone()).unwrap();
    let session = Arc::new(IndexedSpeechSession::new(
        worker(
            &root.0,
            &exe,
            &family,
            "fixture",
            VendorWorkerContract::Silero,
        )
        .await,
        NativeRevisionChoice {
            model_id: "fixture".into(),
            manifest_sha256: [0xa; 32],
            backend: NativeBackend::Cpu,
        },
        family.clone(),
        claim,
    ));
    native
        .state
        .lock()
        .await
        .indexed_speech
        .insert(NativeSpeechKind::Tts, session.clone());
    let inference = registry.inference_gate(AiService::Tts).await;
    let cancel = CancellationToken::new();
    let result = {
        let publication = native.publish_worker_update(&old, &next, &records, None, None, &cancel);
        tokio::pin!(publication);
        assert!(
            tokio::time::timeout(Duration::from_millis(20), &mut publication)
                .await
                .is_err()
        );
        cancel.cancel();
        let result = tokio::time::timeout(Duration::from_secs(1), &mut publication)
            .await
            .unwrap();
        drop(inference);
        result
    };
    assert_eq!(result.unwrap_err(), "Installation cancelled");
    assert_eq!(
        worker_store::active_package(&packages, &family).unwrap(),
        Some(old)
    );
    assert_eq!(registry.active(AiService::Tts).unwrap(), Some(expected));
    assert!(Arc::ptr_eq(
        native
            .state
            .lock()
            .await
            .indexed_speech
            .get(&NativeSpeechKind::Tts)
            .unwrap(),
        &session
    ));
    assert_eq!(
        session
            .snapshot(NativeSpeechKind::Tts)
            .worker
            .unwrap()
            .phase,
        NativePhase::Ready
    );
    drop(session);
    native.shutdown().await;
}

#[tokio::test]
async fn all_four_tts_route_through_one_rvc_session_and_release_on_disable() {
    let root = FixtureRoot(std::env::temp_dir().join(format!("rvc-routing-{}", Uuid::new_v4())));
    fs::create_dir_all(&root.0).unwrap();
    let exe = root.0.join("worker");
    assert!(
        std::process::Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
            .args([
                "--edition=2024",
                concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/native_rvc_protocol_worker.rs"
                ),
                "-o"
            ])
            .arg(&exe)
            .status()
            .unwrap()
            .success()
    );
    let receipts = root.0.join("AIData/WorkerPackages");
    fs::create_dir_all(&receipts).unwrap();
    let set_root = root.0.join("AIData/VoiceSets");
    let voice_set = create_voice_set(&set_root);
    let rvc = InstalledWorkerReference {
        model_id: "rvc_fixture".into(),
        package_id: receipt(&receipts, "rvc-v2", "rvc_fixture", "voice_conversion").await,
    };
    let execution = WorkerExecutionPreference {
        backend: NativeBackend::Cpu,
        gpu: None,
    };
    let mut initial = AppSettings::initial_profile();
    initial.speech.tts.enabled = true;
    initial.speech.tts.backend = TtsBackend::Local;
    initial.speech.voice_set = Some(voice_set.clone());
    initial.speech.rvc_model = Some(rvc.clone());
    initial
        .native_workers
        .set("rvc-v2".into(), rvc.model_id.clone(), execution);
    let settings = SettingsLifecycle::prepare(SettingsConfig {
        source: SettingsSource::initial(initial),
        repository: Arc::new(MemorySettingsRepository::new()),
    })
    .await
    .unwrap();
    let owner = settings.owner();
    let registry = ServiceWorkerRegistry::new();
    let native = AiHubNativeService::with_profile_settings(
        root.0.clone(),
        registry.clone(),
        InstallationOwner::new(root.0.join("AIData")),
        Some(owner.clone()),
    );
    let router = RoutedSpeechVoice::new(
        owner.clone(),
        Arc::new(UnavailableVoiceProvider),
        Some(native.clone()),
        registry.clone(),
    );
    let set = VoiceSet::open(&set_root, &voice_set).unwrap();
    let voice = set.rvc_voice(CharacterId::Crazy).unwrap();
    voice.verify().unwrap();
    let rvc_claim = registry
        .claim(ServiceModel {
            service: AiService::VoiceConversion,
            model: AiModelIdentity {
                model_id: rvc.model_id.clone(),
                implementation: WorkerImplementation::Rust,
                source: Some(NativeModelSource::from_key(&rvc.package_id)),
            },
        })
        .unwrap();
    let presenter = crate::presentation::RuntimeStatePresenter::new(std::sync::Weak::new())
        .with_native_owner(Arc::downgrade(&native), std::sync::Weak::new());
    let mut observation = presenter.observe();
    assert_eq!(
        observation
            .sample()
            .unwrap()
            .service(AiService::VoiceConversion)
            .phase,
        super::super::runtime_status::RuntimePhase::Stopped
    );
    *native.rvc.lock().await = Some(RvcSession::new(
        worker(
            &root.0,
            &exe,
            "rvc-v2",
            "rvc_fixture",
            VendorWorkerContract::Rvc,
        )
        .await,
        rvc.clone(),
        execution,
        voice.clone(),
        rvc_claim,
    ));
    let ready = tokio::time::timeout(Duration::from_secs(1), observation.changed())
        .await
        .unwrap();
    assert_eq!(
        ready.service(AiService::VoiceConversion).phase,
        super::super::runtime_status::RuntimePhase::ModelReady
    );
    {
        let _busy = native.rvc.lock().await;
        assert_eq!(
            presenter.snapshot().service(AiService::VoiceConversion),
            ready.service(AiService::VoiceConversion)
        );
        assert_eq!(observation.sample(), None);
    }
    let speak = |character| {
        router.synthesize(
            Arc::from("test"),
            VoiceOptions {
                voice: String::new(),
                character: Some(character),
                volume: Volume::new(100).unwrap(),
            },
        )
    };
    for (family, contract, source_rate) in [
        ("silero-tts", VendorWorkerContract::Silero, 48000),
        ("fish-speech-1.5", VendorWorkerContract::FishSpeech, 44100),
        ("f5-tts", VendorWorkerContract::F5, 24000),
        ("omnivoice", VendorWorkerContract::OmniVoice, 24000),
    ] {
        let revision = receipt(&receipts, family, "fixture", "tts").await;
        let model = SpeechModelReference::rust("fixture", &revision);
        assert!(native.validate_tts_conversion(&model, true).is_ok());
        assert!(native.validate_tts_conversion(&model, false).is_ok());
        owner
            .edit_checked::<SpeechSettings>(|speech| {
                speech.select_model(AiService::Tts, Some(model.clone()))?;
                speech.set_rvc_enabled(&model, true)
            })
            .unwrap();
        let claim = registry
            .claim(ServiceModel {
                service: AiService::Tts,
                model: model.clone(),
            })
            .unwrap();
        let session = IndexedSpeechSession::new(
            worker(&root.0, &exe, family, "fixture", contract).await,
            NativeRevisionChoice {
                model_id: "fixture".into(),
                manifest_sha256: [0xa; 32],
                backend: NativeBackend::Cpu,
            },
            family.into(),
            claim,
        );
        native
            .state
            .lock()
            .await
            .indexed_speech
            .insert(NativeSpeechKind::Tts, Arc::new(session));
        let converted = speak(CharacterId::Crazy).await.unwrap();
        assert_eq!(
            u32::from_le_bytes(converted.bytes[24..28].try_into().unwrap()),
            40000
        );
        assert_eq!(
            i16::from_le_bytes(converted.bytes[44..46].try_into().unwrap()),
            111
        );
        let selected_set = owner
            .snapshot_all()
            .unwrap()
            .values
            .speech
            .voice_set
            .clone();
        owner
            .edit_checked::<SpeechSettings>(|speech| {
                if family == "silero-tts" {
                    speech.voice_set = None;
                }
                speech.set_rvc_enabled(&model, false)
            })
            .unwrap();
        let direct = speak(CharacterId::Crazy).await.unwrap();
        assert_eq!(
            u32::from_le_bytes(direct.bytes[24..28].try_into().unwrap()),
            source_rate
        );
        owner
            .edit_checked::<SpeechSettings>(|speech| {
                speech.voice_set = selected_set;
                speech.set_rvc_enabled(&model, true)
            })
            .unwrap();
        if family != "omnivoice" {
            native
                .state
                .lock()
                .await
                .indexed_speech
                .remove(&NativeSpeechKind::Tts)
                .unwrap()
                .stop()
                .await
                .unwrap();
        } else {
            let kind = speak(CharacterId::Kind).await.unwrap();
            assert_eq!(
                i16::from_le_bytes(kind.bytes[44..46].try_into().unwrap()),
                222
            );
            let crazy = speak(CharacterId::Crazy).await.unwrap();
            assert_eq!(
                i16::from_le_bytes(crazy.bytes[44..46].try_into().unwrap()),
                111
            );
            owner
                .edit_checked::<SpeechSettings>(|speech| speech.set_rvc_enabled(&model, false))
                .unwrap();
            native.reconcile_rvc().await;
            assert!(native.rvc.lock().await.is_none());
            assert!(
                registry
                    .active(AiService::VoiceConversion)
                    .unwrap()
                    .is_none()
            );
        }
    }
    let log = fs::read_to_string(root.0.join("rvc-v2.log")).unwrap();
    assert_eq!(log.lines().filter(|line| *line == "start").count(), 1);
    assert_eq!(log.lines().filter(|line| *line == "load").count(), 1);
    assert_eq!(log.lines().filter(|line| *line == "set_voice").count(), 2);
    assert_eq!(log.lines().filter(|line| *line == "warmup").count(), 3);
    for rate in [24000, 44100, 48000] {
        assert!(log.contains(&format!("input_rate:{rate}")));
    }
    assert!(log.contains("shutdown"));
    let selected = owner
        .snapshot_all()
        .unwrap()
        .values
        .speech
        .tts_model
        .clone()
        .unwrap();
    owner
        .edit_checked::<SpeechSettings>(|speech| speech.set_rvc_enabled(&selected, true))
        .unwrap();
    let claim = registry
        .claim(ServiceModel {
            service: AiService::VoiceConversion,
            model: AiModelIdentity {
                model_id: rvc.model_id.clone(),
                implementation: WorkerImplementation::Rust,
                source: Some(NativeModelSource::from_key(&rvc.package_id)),
            },
        })
        .unwrap();
    *native.rvc.lock().await = Some(RvcSession::new(
        worker(
            &root.0,
            &exe,
            "rvc-v2",
            "rvc_fixture",
            VendorWorkerContract::Rvc,
        )
        .await,
        rvc,
        execution,
        voice,
        claim,
    ));
    assert!(
        speak(CharacterId::Cappie).await.is_err(),
        "RVC failure must not return the direct TTS audio"
    );
    assert!(native.rvc.lock().await.is_none());
    assert!(
        registry
            .active(AiService::VoiceConversion)
            .unwrap()
            .is_none()
    );
    native.shutdown().await;
}

#[tokio::test]
async fn manually_initialized_tts_is_retired_when_voice_is_disabled() {
    use crate::ai_runtime::live_speech::{LiveSpeechRuntime, watch_speech_settings};
    use crate::ai_runtime::runtime_status::RuntimePhase;
    use crate::audio::controller::SpeechSessionController;

    let root =
        FixtureRoot(std::env::temp_dir().join(format!("manual-tts-disable-{}", Uuid::new_v4())));
    fs::create_dir_all(&root.0).unwrap();
    let exe = root.0.join("worker");
    assert!(
        std::process::Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
            .args([
                "--edition=2024",
                concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/native_rvc_protocol_worker.rs"
                ),
                "-o"
            ])
            .arg(&exe)
            .status()
            .unwrap()
            .success()
    );

    let revision = "f5-tts".to_owned();
    let model = SpeechModelReference::rust("fixture", &revision);
    let mut initial = AppSettings::initial_profile();
    initial.speech.tts.enabled = true;
    initial.speech.tts.backend = TtsBackend::Local;
    initial.speech.tts.local_auto_load = false;
    initial
        .speech
        .select_model(AiService::Tts, Some(model.clone()))
        .unwrap();
    let settings = SettingsLifecycle::prepare(SettingsConfig {
        source: SettingsSource::initial(initial),
        repository: Arc::new(MemorySettingsRepository::new()),
    })
    .await
    .unwrap();
    let owner = settings.owner();
    let registry = ServiceWorkerRegistry::new();
    let native = AiHubNativeService::with_profile_settings(
        root.0.clone(),
        registry.clone(),
        InstallationOwner::new(root.0.join("AIData")),
        Some(owner.clone()),
    );
    let claim = registry
        .claim(ServiceModel {
            service: AiService::Tts,
            model,
        })
        .unwrap();
    let session = IndexedSpeechSession::new(
        worker(&root.0, &exe, "f5-tts", "fixture", VendorWorkerContract::F5).await,
        NativeRevisionChoice {
            model_id: "fixture".into(),
            manifest_sha256: [0xa; 32],
            backend: NativeBackend::Cpu,
        },
        "f5-tts".into(),
        claim,
    );
    native
        .state
        .lock()
        .await
        .indexed_speech
        .insert(NativeSpeechKind::Tts, Arc::new(session));
    let live = Arc::new(LiveSpeechRuntime::new(native.clone(), registry.clone()));
    let mut observed = live.observe();
    let stop = CancellationToken::new();
    let task = tokio::spawn(watch_speech_settings(
        live,
        owner.clone(),
        Arc::new(Mutex::new(SpeechSessionController::default())),
        owner.subscribe(),
        stop.clone(),
    ));
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if observed.borrow_and_update().service(AiService::Tts).phase
                == RuntimePhase::ModelReady
            {
                break;
            }
            observed.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert!(registry.active(AiService::Tts).unwrap().is_some());
    owner
        .edit_checked::<SpeechSettings>(|speech| {
            speech.tts.enabled = false;
            Ok(())
        })
        .unwrap();
    tokio::time::timeout(Duration::from_secs(6), async {
        loop {
            if observed.borrow_and_update().service(AiService::Tts).phase == RuntimePhase::Stopped {
                break;
            }
            observed.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert!(registry.active(AiService::Tts).unwrap().is_none());
    assert!(
        !native
            .state
            .lock()
            .await
            .indexed_speech
            .contains_key(&NativeSpeechKind::Tts)
    );
    assert!(
        fs::read_to_string(root.0.join("f5-tts.log"))
            .unwrap()
            .contains("shutdown")
    );
    stop.cancel();
    task.await.unwrap();
    native.shutdown().await;
}
