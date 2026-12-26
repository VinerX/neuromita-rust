use std::{collections::BTreeMap, num::NonZeroUsize, path::PathBuf, time::Duration};

use serde_json::{Value, json};

use crate::{
    ai_runtime::native_worker_weights::WorkerModelRequest,
    app::{ApplicationConfig, ApplicationLifecycle, RuntimeLimits},
    generation::ResponseGenerator,
    presentation::NativeHubApi,
    settings::McpSettings,
};

mod offline_speech;

struct McpClient {
    request: reqwest::RequestBuilder,
    next_id: u64,
}

impl McpClient {
    async fn json(response: reqwest::Response) -> Value {
        let body = response.text().await.unwrap();
        let json = body
            .lines()
            .filter_map(|line| line.strip_prefix("data:").map(str::trim))
            .find(|data| !data.is_empty())
            .unwrap_or(&body);
        serde_json::from_str(json).unwrap_or_else(|error| panic!("{error}: {body}"))
    }

    async fn connect(endpoint: &str) -> Self {
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(70))
            .build()
            .unwrap();
        let request = client
            .post(endpoint)
            .header("Accept", "application/json, text/event-stream");
        let initialize = request
            .try_clone()
            .unwrap()
            .json(&json!({
                "jsonrpc":"2.0","id":1,"method":"initialize",
                "params":{"protocolVersion":"2025-03-26","capabilities":{},
                    "clientInfo":{"name":"beat-this-acceptance","version":"1"}}
            }))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        let session = initialize.headers().get("mcp-session-id").unwrap().clone();
        let response = Self::json(initialize).await;
        let protocol = response["result"]["protocolVersion"].as_str().unwrap();
        let request = request
            .header("mcp-session-id", session)
            .header("mcp-protocol-version", protocol);
        request
            .try_clone()
            .unwrap()
            .json(&json!({
                "jsonrpc":"2.0","method":"notifications/initialized"
            }))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        Self {
            request,
            next_id: 2,
        }
    }

    async fn call(&mut self, name: &str, arguments: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let response = self
            .request
            .try_clone()
            .unwrap()
            .timeout(match name {
                "presenter_worker_model_start" => Duration::from_secs(285),
                _ => Duration::from_secs(70),
            })
            .json(&json!({
                "jsonrpc":"2.0","id":id,"method":"tools/call",
                "params":{"name":name,"arguments":arguments}
            }))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        let response = Self::json(response).await;
        assert_eq!(response["id"], id);
        assert!(response.get("error").is_none(), "{name}: {response}");
        assert_ne!(response["result"]["isError"], true, "{name}: {response}");
        response["result"]["structuredContent"].clone()
    }
}

async fn start_worker_acceptance(
    allow_content: bool,
) -> (std::path::PathBuf, ApplicationLifecycle, McpClient) {
    let scratch = std::env::var_os("NEUROMITA_TEST_WORKER_SCRATCH")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let root = scratch.join(format!("nm-beat-mcp-{}", uuid::Uuid::new_v4()));
    let (app, mcp) = open_worker_acceptance(&root, allow_content).await;
    (root, app, mcp)
}

async fn open_worker_acceptance(
    root: &std::path::Path,
    allow_content: bool,
) -> (ApplicationLifecycle, McpClient) {
    let limit = NonZeroUsize::new(16).unwrap();
    let config = ApplicationConfig::persistent_unconfigured(
        ResponseGenerator::new([]).unwrap(),
        RuntimeLimits {
            request_queue: limit,
            discovery_buffer: limit,
            character_commands: limit,
            presenter_updates: limit,
            retained_finished: limit,
        },
        "127.0.0.1:0".parse().unwrap(),
        root,
    )
    .unwrap()
    .with_ai_hub_install_root(root.to_owned());
    let app = ApplicationLifecycle::start(config).await.unwrap();
    let port_probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/mcp", port_probe.local_addr().unwrap());
    drop(port_probe);
    let mut status = app.mcp_status();
    app.presenter()
        .settings
        .set_mcp(McpSettings {
            enabled: true,
            endpoint: endpoint.clone(),
            allow_write: true,
            allow_content,
        })
        .unwrap();
    tokio::time::timeout(
        Duration::from_secs(10),
        status.wait_for(|state| {
            state.endpoint == endpoint && (state.active || state.error.is_some())
        }),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(status.borrow().active, "{:?}", status.borrow().error);

    let mcp = McpClient::connect(&endpoint).await;
    (app, mcp)
}

async fn install_weights(mcp: &mut McpClient, selector: Value, deadline: Duration) {
    let install = mcp.call("presenter_worker_model_install", selector).await;
    wait_for_native_install(mcp, &install, deadline).await;
}

async fn wait_for_native_install(
    mcp: &mut McpClient,
    install: &Value,
    deadline: Duration,
) -> Value {
    let operation = install["result"]["result"]["operation_id"]
        .as_str()
        .expect("native install operation ID");
    tokio::time::timeout(deadline, async {
        loop {
            let result = mcp
                .call(
                    "presenter_worker_install_status",
                    json!({"operation_id":operation}),
                )
                .await;
            let state = &result["snapshot"]["operation"];
            assert_eq!(state["operation_id"], operation, "{result}");
            if state["succeeded"].is_boolean() {
                assert_eq!(state["succeeded"], true, "{result}");
                return state.clone();
            }
            let revision = state["revision"].as_u64().unwrap();
            mcp.call(
                "presenter_wait",
                json!({
                    "target":"native_download","after_revision":revision,"timeout_ms":15000
                }),
            )
            .await;
        }
    })
    .await
    .unwrap()
}

async fn wait_for_service_model(app: &ApplicationLifecycle, model: &str, deadline: Duration) {
    let native = app.ai_hub_native().unwrap();
    tokio::time::timeout(deadline, async {
        loop {
            let snapshot = native.snapshot().await.unwrap();
            if snapshot.service_workers.iter().any(|service| {
                service.worker.as_ref().is_some_and(|worker| {
                    worker.model_id == model
                        && worker.phase == crate::ai_runtime::native_model::NativePhase::Ready
                })
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    })
    .await
    .expect("saved selection must launch in the normal speech runtime");
}

fn fixture_voice_set(root: &std::path::Path, wav: &[u8], transcript: &str) -> Value {
    let hash = |bytes: &[u8]| {
        ring::digest::digest(&ring::digest::SHA256, bytes)
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    let artifact = |path: &str, bytes: &[u8]| json!({"path":path,"size_bytes":bytes.len(),"sha256":hash(bytes)});
    let manifest = json!({"schema_version":1,"id":"worker-check","version":"1.0.0","name":"Worker check","locale":"ru","authors":["Test"],"license":"test","characters":[{"character":"Crazy","short_reference":{"audio":artifact("voice.wav",wav),"transcript":artifact("voice.txt",transcript.as_bytes())},"long_reference":null,"rvc_v2":null}]});
    let bytes = serde_json::to_vec(&manifest).unwrap();
    let revision = hash(&bytes);
    let directory = root.join("AIData/VoiceSets/worker-check").join(&revision);
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("voice.wav"), wav).unwrap();
    std::fs::write(directory.join("voice.txt"), transcript).unwrap();
    std::fs::write(directory.join("manifest.json"), bytes).unwrap();
    json!({"id":"worker-check","revision":revision})
}

async fn package_plan(mcp: &mut McpClient, id: &str) -> Value {
    let packages = mcp.call("presenter_worker_packages", json!({})).await;
    let package = &packages["snapshot"]["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["package"]["package_id"] == id)
        .unwrap()["package"];
    let result = mcp
        .call(
            "presenter_worker_package_plan",
            json!({
                "package_id":id,"archive_sha256":package["sha256"]
            }),
        )
        .await;
    result["snapshot"]["plan"].clone()
}

async fn install_cuda(mcp: &mut McpClient) {
    let runtime = mcp.call("presenter_worker_cuda_runtime", json!({})).await;
    let accepted = mcp
        .call(
            "presenter_worker_cuda_runtime_install",
            json!({
                "revision":runtime["snapshot"]["plan"]["revision"]
            }),
        )
        .await;
    wait_for_native_install(mcp, &accepted, Duration::from_secs(600)).await;
}

async fn install_tensorrt(mcp: &mut McpClient) -> Value {
    assert_eq!(
        std::env::var("NEUROMITA_TEST_TENSORRT_LICENSE_ACCEPTED").as_deref(),
        Ok("1"),
        "Accept the NVIDIA license before running TensorRT acceptance"
    );
    let plan = mcp
        .call("presenter_worker_tensorrt_runtime", json!({}))
        .await;
    let revision = &plan["snapshot"]["plan"]["revision"];
    let accepted = mcp
        .call(
            "presenter_worker_tensorrt_runtime_install",
            json!({"revision":revision,"license_accepted":true}),
        )
        .await;
    wait_for_native_install(mcp, &accepted, Duration::from_secs(600)).await;
    let installed = mcp
        .call("presenter_worker_tensorrt_runtime", json!({}))
        .await;
    assert!(
        installed["snapshot"]["plan"]["runtime"].is_object(),
        "{installed}"
    );
    installed["snapshot"]["plan"]["runtime"].clone()
}

async fn install_local_worker(
    mcp: &mut McpClient,
    native: &NativeHubApi,
    plan: &Value,
    model_id: Option<&str>,
    backend: &str,
    gpu_luid: Option<&str>,
    paths: BTreeMap<String, PathBuf>,
) -> Value {
    let package_id = plan["package"]["package_id"].as_str().unwrap();
    let sha = plan["package"]["sha256"].as_str().unwrap();
    let model = model_id.unwrap_or_else(|| plan["models"][0]["model_id"].as_str().unwrap());
    if plan["backends"]
        .as_array()
        .unwrap()
        .iter()
        .any(|plan| plan["backend"] == backend && plan["needs_cuda_runtime"] == true)
    {
        install_cuda(mcp).await;
    }
    mcp.call(
        "presenter_worker_package_install",
        json!({
            "package_id":package_id,"archive_sha256":sha,"backend":backend
        }),
    )
    .await;
    let files = paths.len();
    let (request, weights) = native
        .preview_worker_weights(
            WorkerModelRequest {
                package_id: package_id.into(),
                archive_sha256: sha.into(),
                model_id: model.into(),
                local_artifacts: Default::default(),
                tensorrt: None,
            },
            paths,
        )
        .await
        .unwrap();
    assert!(weights.size_bytes() > 100_000_000);
    let mut selector = json!({
        "package_id":package_id,"archive_sha256":sha,"model_id":model,"local_artifacts":request.local_artifacts
    });
    let preview = mcp
        .call("presenter_worker_model_plan", selector.clone())
        .await;
    assert_eq!(
        preview["snapshot"]["plan"]["downloads"]
            .as_array()
            .unwrap()
            .len(),
        files
    );
    install_weights(mcp, selector.clone(), Duration::from_secs(300)).await;
    for artifact in selector["local_artifacts"]
        .as_object_mut()
        .unwrap()
        .values_mut()
    {
        artifact.as_object_mut().unwrap().remove("source");
    }
    selector["backend"] = json!(backend);
    if backend == "trt" {
        selector["tensorrt"] = install_tensorrt(mcp).await;
    }
    if let Some(luid) = gpu_luid {
        selector["gpu_luid"] = json!(luid);
    }
    selector
}

async fn start_local_worker(
    mcp: &mut McpClient,
    native: &NativeHubApi,
    plan: &Value,
    model_id: Option<&str>,
    backend: &str,
    gpu_luid: Option<&str>,
    paths: BTreeMap<String, PathBuf>,
) -> uuid::Uuid {
    let selector =
        install_local_worker(mcp, native, plan, model_id, backend, gpu_luid, paths).await;
    let started = mcp.call("presenter_worker_model_start", selector).await;
    let worker = &started["result"]["result"];
    assert_eq!(worker["phase"], "Ready", "{started}");
    assert_eq!(worker["backend"], backend, "{started}");
    worker["session_id"].as_str().unwrap().parse().unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "imports local voice weights and runs the released RVC worker on a real selected Windows GPU"]
async fn indexed_rvc_imports_weights_and_uses_selected_gpu_through_mcp() {
    let _serial = crate::runtime::CORE_TEST_MUTEX.lock().await;
    let inputs = PathBuf::from(
        std::env::var_os("NEUROMITA_TEST_RVC_ROOT").expect("legacy model installation root"),
    );
    let (root, app, mut mcp) = start_worker_acceptance(true).await;
    let plan = package_plan(&mut mcp, "rvc-v2").await;
    let backend = std::env::var("NEUROMITA_TEST_RVC_BACKEND").unwrap_or_else(|_| "cuda".into());
    let encoded_backend = plan["backends"]
        .as_array()
        .unwrap()
        .iter()
        .find(|choice| choice["backend"] == backend)
        .unwrap();
    let adapter = encoded_backend["adapters"]
        .as_array()
        .unwrap()
        .iter()
        .find(|adapter| adapter["device_argument"][0] == "--gpu-id")
        .unwrap();
    let luid = adapter["luid"].as_str().unwrap();
    let native = app.ai_hub_native().unwrap();
    let rvc = install_local_worker(
        &mut mcp,
        &NativeHubApi::new(native.clone()),
        &plan,
        None,
        &backend,
        Some(luid),
        [
            ("--hubert".into(), inputs.join("hubert_base.pt")),
            ("--rmvpe".into(), inputs.join("rmvpe.pt")),
        ]
        .into(),
    )
    .await;
    mcp.call("presenter_worker_execution_save", json!({"package_id":"rvc-v2","archive_sha256":rvc["archive_sha256"],"model_id":rvc["model_id"],"backend":backend,"gpu_luid":luid})).await;
    let installed = package_plan(&mut mcp, "rvc-v2").await;
    let receipt = installed["service_installations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|receipt| receipt["model_id"] == rvc["model_id"])
        .unwrap();
    mcp.call("presenter_speech_settings",json!({"action":"select_rvc","rvc_model":{"model_id":receipt["model_id"],"package_id":receipt["package_id"]}})).await;
    let archive = root.join("rvc-fixture.tar");
    // The fixture explicitly maps the available checkpoint to the probe's character.
    let created = mcp.call("presenter_speech_settings",json!({"action":"create_voice_set_archive","path":archive,"draft":{"id":"rvc-acceptance","version":"1","name":"RVC acceptance","locale":"ru","authors":["Test"],"license":"test","characters":[{"character":"Crazy","rvc_v2":{"checkpoint":inputs.join("Models/MitaKind.pth")}}]}})).await;
    let identity = created["result"]["result"]["identity"].clone();
    let imported = mcp
        .call(
            "presenter_speech_settings",
            json!({"action":"import_voice_set","path":archive}),
        )
        .await;
    wait_for_native_install(&mut mcp, &imported, Duration::from_secs(300)).await;
    mcp.call(
        "presenter_speech_settings",
        json!({"action":"select_voice_set","selection":identity}),
    )
    .await;
    let silero = package_plan(&mut mcp, "silero-tts").await;
    let sha = &silero["package"]["sha256"];
    mcp.call(
        "presenter_worker_package_install",
        json!({"package_id":"silero-tts","archive_sha256":sha,"backend":"flex"}),
    )
    .await;
    install_weights(
        &mut mcp,
        json!({"package_id":"silero-tts","archive_sha256":sha,"model_id":"v3_en"}),
        Duration::from_secs(300),
    )
    .await;
    mcp.call(
        "presenter_worker_execution_save",
        json!({"package_id":"silero-tts","archive_sha256":sha,"model_id":"v3_en","backend":"flex"}),
    )
    .await;
    let installed = package_plan(&mut mcp, "silero-tts").await;
    let receipt = installed["service_installations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|receipt| receipt["model_id"] == "v3_en")
        .unwrap();
    let mut tts = app.presenter().settings.tts.preferences.get();
    tts.enabled = true;
    tts.local_auto_load = true;
    tts.backend = crate::settings::TtsBackend::Local;
    app.presenter().settings.tts.preferences.set(tts).unwrap();
    mcp.call("presenter_speech_settings",json!({"action":"select_model","service":"tts","model":{"model_id":"v3_en","implementation":"rust","source":{"kind":"worker","package_id":receipt["package_id"]}}})).await;
    wait_for_service_model(&app, "v3_en", Duration::from_secs(180)).await;
    let audio = native
        .probe_routed_tts("Hello, world!", "en_0")
        .await
        .unwrap();
    assert_eq!(
        u32::from_le_bytes(audio.bytes[24..28].try_into().unwrap()),
        40000
    );
    assert!(audio.bytes.len() > 44);
    let ready = package_plan(&mut mcp, "rvc-v2").await;
    assert!(
        ready["service_installations"]
            .as_array()
            .unwrap()
            .iter()
            .any(
                |receipt| receipt["model_id"] == rvc["model_id"] && receipt["worker_ready"] == true
            )
    );
    println!(
        "Silero + RVC: separate engine and voice resources, {backend}, adapter {}, generated 40 kHz WAV through production routing",
        adapter["name"]
    );
    app.shutdown().await.unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "installs OmniVoice using a local copy matching the published weight plan and runs CUDA inference"]
async fn indexed_omnivoice_uses_publisher_verified_local_weights_through_mcp() {
    let _serial = crate::runtime::CORE_TEST_MUTEX.lock().await;
    let inputs = PathBuf::from(
        std::env::var_os("NEUROMITA_TEST_OMNIVOICE_ROOT").expect("OmniVoice cache directory"),
    );
    let (root, app, mut mcp) = start_worker_acceptance(true).await;
    let native = app.ai_hub_native().unwrap();
    let plan = package_plan(&mut mcp, "omnivoice").await;
    let session_id = start_local_worker(
        &mut mcp,
        &NativeHubApi::new(native.clone()),
        &plan,
        None,
        "cuda",
        None,
        [
            ("--checkpoint".into(), inputs.join("model.safetensors")),
            ("--config".into(), inputs.join("config.json")),
            ("--tokenizer".into(), inputs.join("tokenizer.json")),
            (
                "--codec-checkpoint".into(),
                inputs.join("audio_tokenizer/model.safetensors"),
            ),
            (
                "--codec-config".into(),
                inputs.join("audio_tokenizer/config.json"),
            ),
        ]
        .into(),
    )
    .await;
    let result = native.probe_indexed_worker(session_id, json!({
        "tts_version":1,"text":"This is a test of the native voice worker.",
        "reference_text":"When you call someone who is thousands of miles away, you are using a satellite.",
        "steps":4,"seed":42,"language":"en"
    }), Some(("reference", include_bytes!("../../assets/eval/en-01.wav")))).await.unwrap();
    assert_eq!(result["sample_rate_hz"], 24000, "{result}");
    assert!(
        result["output"]["size_bytes"].as_u64().unwrap() > 44,
        "{result}"
    );
    println!("OmniVoice: all five local artifacts matched publisher; CUDA generated 24 kHz WAV");
    mcp.call(
        "presenter_worker_model_stop",
        json!({"session_id":session_id}),
    )
    .await;
    app.shutdown().await.unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "imports the original Russian GigaAM checkpoint and tokenizer and transcribes on CUDA"]
async fn indexed_local_gigaam_worker_through_mcp() {
    let _serial = crate::runtime::CORE_TEST_MUTEX.lock().await;
    let directory = PathBuf::from(
        std::env::var_os("NEUROMITA_TEST_GIGAAM_ROOT").expect("GigaAM model directory"),
    );
    let (root, app, mut mcp) = start_worker_acceptance(true).await;
    let native = app.ai_hub_native().unwrap();
    let plan = package_plan(&mut mcp, "gigaam-v3").await;
    let session_id = start_local_worker(
        &mut mcp,
        &NativeHubApi::new(native.clone()),
        &plan,
        Some("gigaam_v3_e2e_rnnt"),
        "cuda",
        None,
        [
            ("--checkpoint".into(), directory.join("v3_e2e_rnnt.ckpt")),
            (
                "--tokenizer".into(),
                directory.join("v3_e2e_rnnt_tokenizer.model"),
            ),
        ]
        .into(),
    )
    .await;
    let result = native
        .probe_indexed_worker(
            session_id,
            json!({"gigaam_version":1,"kind":"asr"}),
            Some(("input", include_bytes!("../../assets/eval/ru-01.wav"))),
        )
        .await
        .unwrap();
    assert_eq!(result["sample_rate_hz"], 16000, "{result}");
    assert!(
        result["text"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .contains("звонок"),
        "{result}"
    );
    println!("GigaAM: installed checkpoint and tokenizer; CUDA recognized the Russian fixture");
    mcp.call(
        "presenter_worker_model_stop",
        json!({"session_id":session_id}),
    )
    .await;
    app.shutdown().await.unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "imports original F5-TTS and converted Vocos weights and synthesizes speech on CUDA or TensorRT"]
async fn indexed_local_f5_worker_through_mcp() {
    let _serial = crate::runtime::CORE_TEST_MUTEX.lock().await;
    let directory =
        PathBuf::from(std::env::var_os("NEUROMITA_TEST_F5_ROOT").expect("F5-TTS model directory"));
    let vocos =
        PathBuf::from(std::env::var_os("NEUROMITA_TEST_F5_VOCOS").expect("Vocos safetensors file"));
    let (root, app, mut mcp) = start_worker_acceptance(true).await;
    let native = app.ai_hub_native().unwrap();
    let plan = package_plan(&mut mcp, "f5-tts").await;
    let backend = if std::env::var("NEUROMITA_TEST_TENSORRT_LICENSE_ACCEPTED").as_deref() == Ok("1")
    {
        "trt"
    } else {
        "cuda"
    };
    let hardware = plan["backends"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["backend"] == backend)
        .unwrap();
    let gpu = hardware["adapters"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| {
            row["device_argument"][0] == "--gpu-id"
                && row["device_argument"][1]
                    .as_str()
                    .is_some_and(|id| id.starts_with("pci:"))
        })
        .expect("physical GPU via the published F5 selector");
    let session_id = start_local_worker(
        &mut mcp,
        &NativeHubApi::new(native.clone()),
        &plan,
        Some("f5_tts_ru"),
        backend,
        gpu["luid"].as_str(),
        [
            ("--dit-weights".into(), directory.join("model.safetensors")),
            ("--vocos-weights".into(), vocos),
            ("--vocab".into(), directory.join("vocab.txt")),
        ]
        .into(),
    )
    .await;
    let result = native.probe_indexed_worker(session_id, json!({
        "tts_version":1,"text":"Проверка синтеза речи.","reference_text":"Он сказал, что создал дверной звонок, работающий от Wi-Fi.",
        "steps":4,"seed":42
    }), Some(("reference", include_bytes!("../../assets/eval/ru-01.wav")))).await.unwrap();
    assert_eq!(result["sample_rate_hz"], 24000, "{result}");
    assert!(
        result["output"]["size_bytes"].as_u64().unwrap() > 44,
        "{result}"
    );
    println!("F5-TTS: local DiT, Vocos and vocabulary installed; {backend} generated 24 kHz WAV");
    mcp.call(
        "presenter_worker_model_stop",
        json!({"session_id":session_id}),
    )
    .await;
    if backend == "trt" && std::env::var_os("NEUROMITA_TEST_ROUTE_REFERENCE_TTS").is_some() {
        let archive = &plan["package"]["sha256"];
        let model = "f5_tts_ru";
        mcp.call("presenter_worker_execution_save", json!({"package_id":"f5-tts","archive_sha256":archive,"model_id":model,"backend":backend,"gpu_luid":gpu["luid"]})).await;
        let saved = mcp
            .call(
                "presenter_worker_package_plan",
                json!({"package_id":"f5-tts","archive_sha256":archive}),
            )
            .await;
        let receipt = &saved["snapshot"]["plan"]["service_installations"][0];
        assert_eq!(receipt["model_id"], model);
        let revision = receipt["package_id"].as_str().unwrap();
        let selection = fixture_voice_set(
            &root,
            include_bytes!("../../assets/eval/ru-01.wav"),
            "Он сказал, что создал дверной звонок, работающий от Wi-Fi.",
        );
        mcp.call(
            "presenter_speech_settings",
            json!({"action":"select_voice_set","selection":selection}),
        )
        .await;
        let mut tts = app.presenter().settings.tts.preferences.get();
        tts.enabled = true;
        tts.local_auto_load = true;
        tts.backend = crate::settings::TtsBackend::Local;
        app.presenter().settings.tts.preferences.set(tts).unwrap();
        mcp.call(
            "presenter_speech_settings",
            json!({"action":"select_model","service":"tts",
            "model":{"model_id":model,"implementation":"rust","source":{"kind":"worker","package_id":revision}}}),
        )
        .await;
        wait_for_service_model(&app, model, Duration::from_secs(270)).await;
        let audio = native
            .probe_routed_tts("Проверка синтеза речи.", "worker-check")
            .await
            .unwrap();
        assert_eq!(
            u32::from_le_bytes(audio.bytes[24..28].try_into().unwrap()),
            24_000
        );
        println!(
            "F5-TTS: Core selected the saved TensorRT revision and synthesized through the exact voice set"
        );
    }
    app.shutdown().await.unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "imports Fish Speech and Firefly weights and synthesizes on the selected physical GPU"]
async fn indexed_local_fish_worker_through_mcp() {
    let _serial = crate::runtime::CORE_TEST_MUTEX.lock().await;
    let directory = PathBuf::from(
        std::env::var_os("NEUROMITA_TEST_FISH_ROOT").expect("original Fish Speech directory"),
    );
    let exported = PathBuf::from(
        std::env::var_os("NEUROMITA_TEST_FISH_EXPORT")
            .expect("exported Fish Speech and Firefly directory"),
    );
    let config = PathBuf::from(
        std::env::var_os("NEUROMITA_TEST_FIREFLY_CONFIG")
            .expect("Firefly source configuration file"),
    );
    let (root, app, mut mcp) = start_worker_acceptance(true).await;
    let native = app.ai_hub_native().unwrap();
    let plan = package_plan(&mut mcp, "fish-speech-1.5").await;
    let requested = std::env::var("NEUROMITA_TEST_FISH_BACKEND").ok();
    let backend = requested.as_deref().unwrap_or(
        if std::env::var("NEUROMITA_TEST_TENSORRT_LICENSE_ACCEPTED").as_deref() == Ok("1") {
            "trt"
        } else {
            "cuda"
        },
    );
    let hardware = plan["backends"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["backend"] == backend)
        .unwrap();
    let gpu = hardware["adapters"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| {
            row["device_argument"][0] == "--gpu-id"
                && row["device_argument"][1]
                    .as_str()
                    .is_some_and(|id| id.starts_with("pci:"))
        })
        .expect("physical GPU via the published Fish Speech selector");
    if backend == "wgpu" {
        assert!(
            gpu["device_argument"][1]
                .as_str()
                .unwrap()
                .starts_with("pci:")
        );
        let choice = mcp
            .call(
                "presenter_worker_execution_save",
                json!({"package_id":"fish-speech-1.5", "archive_sha256":plan["package"]["sha256"],
            "model_id":"fish_speech_1_5","backend":backend,"gpu_luid":gpu["luid"]}),
            )
            .await;
        assert_eq!(choice["result"]["result"]["saved"]["gpu_luid"], gpu["luid"]);
    }
    let session_id = start_local_worker(
        &mut mcp,
        &NativeHubApi::new(native.clone()),
        &plan,
        None,
        backend,
        gpu["luid"].as_str(),
        [
            ("--semantic-config".into(), directory.join("config.json")),
            (
                "--semantic-tokenizer".into(),
                directory.join("tokenizer.tiktoken"),
            ),
            (
                "--semantic-manifest".into(),
                exported.join("semantic/manifest.json"),
            ),
            (
                "--semantic-weights".into(),
                exported.join("semantic/semantic.safetensors"),
            ),
            ("--firefly-config".into(), config),
            (
                "--firefly-manifest".into(),
                exported.join("firefly/manifest.json"),
            ),
            (
                "--firefly-weights".into(),
                exported.join("firefly/firefly.safetensors"),
            ),
        ]
        .into(),
    )
    .await;
    let result = native.probe_indexed_worker(session_id, json!({
        "tts_version":1,"text":"A quick voice test.",
        "reference_text":"When you call someone who is thousands of miles away, you are using a satellite.",
        "max_new_tokens":64
    }), Some(("reference", include_bytes!("../../assets/eval/en-01.wav")))).await.unwrap();
    assert_eq!(result["sample_rate_hz"], 44100, "{result}");
    assert!(
        result["output"]["size_bytes"].as_u64().unwrap() > 44,
        "{result}"
    );
    println!(
        "Fish Speech: local semantic and Firefly artifacts installed; {backend} generated 44.1 kHz WAV"
    );
    mcp.call(
        "presenter_worker_model_stop",
        json!({"session_id":session_id}),
    )
    .await;
    app.shutdown().await.unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "downloads verified model weights and executes the official indexed Windows workers"]
async fn indexed_worker_weights_install_and_start_through_mcp() {
    let _serial = crate::runtime::CORE_TEST_MUTEX.lock().await;
    let (root, app, mut mcp) = start_worker_acceptance(true).await;
    let whisper_cuda = std::env::var_os("NEUROMITA_TEST_INDEXED_WHISPER_CUDA").is_some();
    let semantic_cpu = std::env::var_os("NEUROMITA_TEST_INDEXED_SEMANTIC_CPU").is_some();
    if whisper_cuda {
        install_cuda(&mut mcp).await;
    }
    let packages = mcp.call("presenter_worker_packages", json!({})).await;
    let packages = packages["snapshot"]["packages"].as_array().unwrap();
    for (id, model, backend) in [
        ("beat-this", "beat_this_small1", Some("cpu")),
        ("silero-tts", "v3_en", Some("flex")),
        (
            "whisper",
            "whisper_large_v3_turbo",
            whisper_cuda.then_some("cuda"),
        ),
        ("omnivoice", "omnivoice", None),
        (
            "semantic",
            "sentence-transformers/all-MiniLM-L6-v2",
            semantic_cpu.then_some("cpu"),
        ),
    ] {
        let package = &packages
            .iter()
            .find(|row| row["package"]["package_id"] == id)
            .unwrap()["package"];
        let mut selector =
            json!({"package_id":id,"archive_sha256":package["sha256"],"model_id":model});
        let preview = mcp
            .call("presenter_worker_model_plan", selector.clone())
            .await;
        assert_eq!(preview["snapshot"]["plan"]["model_id"], model, "{preview}");
        assert!(
            !preview["snapshot"]["plan"]["downloads"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        let Some(backend) = backend else {
            println!("{id} {model}: verified published weight plan");
            continue;
        };
        mcp.call(
            "presenter_worker_package_install",
            json!({
                "package_id":id, "archive_sha256":package["sha256"], "backend":backend
            }),
        )
        .await;
        install_weights(
            &mut mcp,
            selector.clone(),
            Duration::from_secs(if backend == "cuda" { 600 } else { 180 }),
        )
        .await;
        selector["backend"] = json!(backend);
        let started = mcp.call("presenter_worker_model_start", selector).await;
        let worker = &started["result"]["result"];
        assert_eq!(worker["phase"], "Ready", "{started}");
        assert_eq!(worker["backend"], backend, "{started}");
        let session_id = worker["session_id"].as_str().unwrap().parse().unwrap();
        let native = app.ai_hub_native().unwrap();
        if id == "beat-this" {
            let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/eval/en-01.wav");
            let response = mcp
                .call(
                    "presenter_worker_probe",
                    json!({
                        "session_id":session_id,
                        "probe":{"kind":"beats","wav_path":fixture}
                    }),
                )
                .await;
            let result = &response["result"]["result"]["probe"];
            assert_eq!(result["kind"], "beats", "{response}");
            assert_eq!(result["sample_rate_hz"], 16000, "{result}");
            let duration = result["duration_seconds"].as_f64().unwrap();
            assert!((6.0..7.0).contains(&duration), "{result}");
            for field in ["beats_seconds", "downbeats_seconds"] {
                let times: Vec<f64> = serde_json::from_value(result[field].clone()).unwrap();
                assert!(
                    times.iter().all(|time| (0.0..=duration).contains(time)),
                    "{result}"
                );
                assert!(
                    times.windows(2).all(|times| times[0] < times[1]),
                    "{result}"
                );
            }
            println!("{id} {model}: inferred beat timestamps on a verified WAV");
        }
        if id == "silero-tts" {
            let response = mcp
                .call(
                    "presenter_worker_probe",
                    json!({
                        "session_id":session_id,
                        "probe":{"kind":"silero","text":"Hello, world!","speaker":"en_0"}
                    }),
                )
                .await;
            let result = &response["result"]["result"]["probe"];
            assert_eq!(result["kind"], "silero", "{response}");
            assert_eq!(result["sample_rate_hz"], 8000, "{result}");
            assert!(result["sample_count"].as_u64().unwrap() > 1000, "{result}");
            assert!(result["peak_pcm16"].as_u64().unwrap() > 100, "{result}");
            println!("{id} {model}: generated and verified a non-silent WAV with en_0");
        }
        if id == "whisper" {
            let fixture = include_bytes!("../../assets/eval/en-01.wav");
            for language in ["en", "auto"] {
                let result = native
                    .probe_indexed_worker(
                        session_id,
                        json!({"asr_version": 1, "language":language}),
                        Some(("input", fixture)),
                    )
                    .await
                    .unwrap();
                assert_eq!(result["sample_rate_hz"], 16000, "{result}");
                assert!(
                    (6.0..7.0).contains(&result["duration_seconds"].as_f64().unwrap()),
                    "{result}"
                );
                let transcript = result["text"].as_str().unwrap().to_ascii_lowercase();
                assert!(
                    transcript.contains("satellite") && transcript.contains("miles"),
                    "{result}"
                );
            }
            println!(
                "{id} {model}: recognized the speech fixture with explicit and automatic language"
            );
        }
        if id == "semantic" {
            let result = native.probe_indexed_worker(
                session_id, json!({"texts":["A red satellite orbits the Earth.","Bread and coffee."],"purpose":"document"}), None,
            ).await.unwrap();
            assert_eq!(result["dimensions"], 384, "{result}");
            let vectors = result["vectors"].as_array().unwrap();
            assert_eq!(vectors.len(), 2);
            assert_ne!(vectors[0], vectors[1]);
            for vector in vectors {
                let values = vector.as_array().unwrap();
                assert_eq!(values.len(), 384);
                let squared_norm = values
                    .iter()
                    .map(|v| v.as_f64().unwrap().powi(2))
                    .sum::<f64>();
                assert!((squared_norm - 1.0).abs() < 0.001);
            }
            println!("{id} {model}: returned two normalized 384-dimensional embeddings");
        }
        mcp.call(
            "presenter_worker_model_stop",
            json!({"session_id":worker["session_id"]}),
        )
        .await;
        if matches!(id, "silero-tts" | "whisper") {
            let identity = json!({"package_id":id,"archive_sha256":package["sha256"]});
            mcp.call("presenter_worker_execution_save", json!({
                "package_id":id,"archive_sha256":package["sha256"],"model_id":model,"backend":backend
            })).await;
            let plan = mcp.call("presenter_worker_package_plan", identity).await;
            let receipt = &plan["snapshot"]["plan"]["service_installations"][0];
            let revision = receipt["package_id"]
                .as_str()
                .expect("installed speech receipt");
            let service = receipt["service"].as_str().expect("speech service");
            if service == "tts" {
                let mut tts = app.presenter().settings.tts.preferences.get();
                tts.enabled = true;
                tts.local_auto_load = true;
                tts.backend = crate::settings::TtsBackend::Local;
                app.presenter().settings.tts.preferences.set(tts).unwrap();
            }
            mcp.call(
                "presenter_speech_settings",
                json!({"action":"select_model","service":service,
                "model":{"model_id":model,"implementation":"rust","source":{"kind":"worker","package_id":revision}}}),
            )
            .await;
            wait_for_service_model(&app, model, Duration::from_secs(90)).await;
            if service == "tts" {
                let audio = native
                    .probe_routed_tts("Hello, world!", "en_0")
                    .await
                    .unwrap();
                assert!(
                    audio.bytes.len() > 44,
                    "Standalone Silero must produce audio without VoiceSet/RVC"
                );
            } else {
                let transcript = native
                    .probe_routed_asr(include_bytes!("../../assets/eval/en-01.wav"))
                    .await
                    .unwrap();
                assert!(
                    transcript.text.to_ascii_lowercase().contains("satellite"),
                    "{transcript:?}"
                );
            }
            mcp.call(
                "presenter_speech_settings",
                json!({"action":"select_model","service":service,"model":null}),
            )
            .await;
            println!(
                "{id} {model}: {service} selected via MCP and inferred through Core's speech router"
            );
        }
        println!("{id} {model} on {backend}: weights installed, ready, stopped");
    }
    app.shutdown().await.unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "downloads semantic worker and two verified model revisions for real Core recall"]
async fn indexed_knowledge_workers_match_core_recall_after_restart_through_mcp() {
    let _serial = crate::runtime::CORE_TEST_MUTEX.lock().await;
    let (root, app, mut mcp) = start_worker_acceptance(true).await;
    let plan = package_plan(&mut mcp, "semantic").await;
    let archive = &plan["package"]["sha256"];
    let embedding = "sentence-transformers/all-MiniLM-L6-v2";
    let reranker = "cross-encoder/ms-marco-MiniLM-L6-v2";
    mcp.call(
        "presenter_worker_package_install",
        json!({
            "package_id":"semantic","archive_sha256":archive,"backend":"cpu"
        }),
    )
    .await;
    for model in [embedding, reranker] {
        let selection = json!({"package_id":"semantic","archive_sha256":archive,"model_id":model,"backend":"cpu"});
        let mut install = selection.clone();
        install.as_object_mut().unwrap().remove("backend");
        install_weights(&mut mcp, install, Duration::from_secs(240)).await;
        mcp.call("presenter_worker_execution_save", selection).await;
    }
    let plan = mcp
        .call(
            "presenter_worker_package_plan",
            json!({"package_id":"semantic","archive_sha256":archive}),
        )
        .await;
    let installed = plan["snapshot"]["plan"]["service_installations"]
        .as_array()
        .unwrap();
    let revision = |model: &str| {
        installed
            .iter()
            .find(|record| record["model_id"] == model)
            .unwrap()["package_id"]
            .clone()
    };
    let config = json!({
        "embedding":{"model_id":embedding,"package_id":revision(embedding)},
        "reranker":{"model":{"model_id":reranker,"package_id":revision(reranker)},"weight_per_mille":500,"limit":8},
        "cache_entries":32,"fusion":"vector_only"
    });
    let saved = mcp
        .call(
            "presenter_worker_knowledge_save",
            json!({"selection":config}),
        )
        .await;
    assert_eq!(saved["result"]["result"]["restart_required"], false);
    let live_cache = crate::api::KnowledgeCacheApi::preview().unwrap();
    assert_eq!(live_cache.space.model, embedding);
    assert_eq!(live_cache.space.dimensions, 384);
    app.shutdown().await.unwrap();
    drop(mcp);
    let (app, mut mcp) = open_worker_acceptance(&root, true).await;
    let settings = mcp
        .call(
            "presenter_settings_read",
            json!({"area":"native_knowledge"}),
        )
        .await;
    assert_eq!(settings["snapshot"]["values"], config);
    let cache = crate::api::KnowledgeCacheApi::preview().unwrap();
    assert_eq!(cache.space.model, embedding);
    assert_eq!(cache.space.dimensions, 384);
    assert_eq!(cache.total_entries, 0);
    let facts = mcp
        .call("presenter_memories", json!({"character":"Crazy"}))
        .await;
    let message = "The red satellite orbits Earth every ninety minutes.";
    mcp.call(
        "presenter_memory_edit",
        json!({"character":"Crazy","expected_version":facts["snapshot"]["version"],
        "commands":[{"command":"add","priority":"normal","content":message}]}),
    )
    .await;
    let facts = mcp
        .call(
            "presenter_memories",
            json!({"character":"Crazy","include_content":true}),
        )
        .await;
    let fact = facts["snapshot"]["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|fact| fact["content"] == message)
        .unwrap();
    mcp.call(
        "presenter_memory_edit",
        json!({"character":"Crazy","expected_version":facts["snapshot"]["version"],
        "commands":[{"command":"forget","id":fact["id"]}]}),
    )
    .await;
    let recall = mcp
        .call(
            "presenter_memory_recall",
            json!({"character":"Crazy","memory_id":fact["id"],"query_text":"red satellite orbit"}),
        )
        .await;
    assert_eq!(recall["snapshot"]["found"], true, "{recall}");
    assert!(
        recall["snapshot"]["text"]
            .as_str()
            .unwrap()
            .contains(message)
    );
    assert_eq!(
        crate::api::KnowledgeCacheApi::preview()
            .unwrap()
            .total_entries,
        1
    );
    println!(
        "Core RAG used native MiniLM embeddings and reranked the recalled memory after restart"
    );
    app.shutdown().await.unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "reads the official package plan and requires a live CUDA adapter with PCI identity"]
async fn indexed_worker_execution_choices_survive_core_restart_through_mcp() {
    let _serial = crate::runtime::CORE_TEST_MUTEX.lock().await;
    let (root, app, mut mcp) = start_worker_acceptance(false).await;
    let packages = mcp.call("presenter_worker_packages", json!({})).await;
    let package = &packages["snapshot"]["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["package"]["package_id"] == "f5-tts")
        .unwrap()["package"];
    let identity = json!({"package_id":"f5-tts","archive_sha256":package["sha256"]});
    let plan = mcp
        .call("presenter_worker_package_plan", identity.clone())
        .await;
    let backend = plan["snapshot"]["plan"]["backends"]
        .as_array()
        .unwrap()
        .iter()
        .find(|backend| backend["backend"] == "cuda")
        .unwrap();
    let adapter = backend["adapters"]
        .as_array()
        .unwrap()
        .iter()
        .find(|adapter| adapter["pci_address"].is_string() && adapter["device_argument"].is_array())
        .expect("a CUDA adapter with physical PCI identity");
    let luid = adapter["luid"].as_str().unwrap();
    for (model, backend, gpu) in [
        ("f5_tts_ru", "cuda", Some(luid)),
        ("f5_tts_cross_lingual", "wgpu", None),
    ] {
        let mut selection = identity.clone();
        selection["model_id"] = json!(model);
        selection["backend"] = json!(backend);
        if let Some(gpu) = gpu {
            selection["gpu_luid"] = json!(gpu);
        }
        let result = mcp.call("presenter_worker_execution_save", selection).await;
        assert_eq!(
            result["result"]["result"]["saved"],
            json!({
                "backend":backend,"gpu_luid":gpu,"available":true
            })
        );
    }
    app.shutdown().await.unwrap();
    drop(mcp);
    let (app, mut mcp) = open_worker_acceptance(&root, false).await;
    let plan = mcp.call("presenter_worker_package_plan", identity).await;
    assert_eq!(
        plan["snapshot"]["plan"]["saved_execution"],
        json!({
            "f5_tts_ru":{"backend":"cuda","gpu_luid":luid,"available":true},
            "f5_tts_cross_lingual":{"backend":"wgpu","gpu_luid":null,"available":true},
        })
    );
    app.shutdown().await.unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "downloads and verifies the official Vendor-for-burn Windows worker archives"]
async fn indexed_vendor_worker_packages_install_through_mcp() {
    let _serial = crate::runtime::CORE_TEST_MUTEX.lock().await;
    let (root, app, mut mcp) = start_worker_acceptance(false).await;
    let inventory = mcp.call("presenter_worker_packages", json!({})).await;
    let packages = inventory["snapshot"]["packages"].as_array().unwrap();
    let expected_ids = [
        "beat-this",
        "f5-tts",
        "fish-speech-1.5",
        "gigaam-v3",
        "omnivoice",
        "rvc-v2",
        "semantic",
        "silero-tts",
        "whisper",
    ];
    assert!(
        !packages
            .iter()
            .any(|row| row["package"]["package_id"] == "dettato")
    );
    for id in expected_ids {
        let row = packages
            .iter()
            .find(|row| row["package"]["package_id"] == id)
            .unwrap();
        assert_eq!(row["present"], false, "{row}");
        let package = &row["package"];
        let sha = package["sha256"].as_str().unwrap();
        let response = mcp
            .call(
                "presenter_worker_package_plan",
                json!({
                    "package_id":id,"archive_sha256":sha
                }),
            )
            .await;
        let plan = &response["snapshot"]["plan"];
        assert_eq!(plan["package"]["sha256"], sha);
        assert_ne!(plan["executable"]["path"], "");
        let backends = plan["backends"].as_array().unwrap();
        if id == "silero-tts" {
            assert_eq!(backends[0]["backend"], "flex");
        }
        if matches!(
            id,
            "f5-tts"
                | "fish-speech-1.5"
                | "gigaam-v3"
                | "omnivoice"
                | "rvc-v2"
                | "semantic"
                | "whisper"
        ) {
            for variant in backends
                .iter()
                .filter(|row| matches!(row["backend"].as_str(), Some("cuda" | "wgpu" | "trt")))
            {
                assert_eq!(variant["device_selector"], "pci", "{id} {variant}");
            }
        }
        let backend = &backends[0]["backend"];
        let result = mcp
            .call(
                "presenter_worker_package_install",
                json!({
                    "package_id":id,"archive_sha256":sha,"backend":backend
                }),
            )
            .await;
        assert_eq!(result["result"]["result"]["reused"], false, "{result}");
        let package_root = root.join("AIData/WorkerPackages").join(id).join("runtime");
        let executable = package_root.join(plan["executable"]["path"].as_str().unwrap());
        assert!(executable.is_file(), "{executable:?}");
        println!("{id} {} ({backend}) installed", package["package_version"]);
    }
    let installed = mcp.call("presenter_worker_packages", json!({})).await;
    assert_eq!(
        installed["snapshot"]["packages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["present"] == true)
            .count(),
        expected_ids.len()
    );
    let runtime = mcp.call("presenter_worker_cuda_runtime", json!({})).await;
    let plan = &runtime["snapshot"]["plan"];
    assert_eq!(plan["published"], false, "{runtime}");
    let revision = plan["revision"].as_str().unwrap();
    let install = mcp
        .call(
            "presenter_worker_cuda_runtime_install",
            json!({"revision":revision}),
        )
        .await;
    let completed = wait_for_native_install(&mut mcp, &install, Duration::from_secs(600)).await;
    assert_eq!(completed["reused"], false, "{completed}");
    let installed = mcp.call("presenter_worker_cuda_runtime", json!({})).await;
    assert_eq!(
        installed["snapshot"]["plan"]["published"], true,
        "{installed}"
    );
    let reuse = mcp
        .call(
            "presenter_worker_cuda_runtime_install",
            json!({"revision":revision}),
        )
        .await;
    let reused = wait_for_native_install(&mut mcp, &reuse, Duration::from_secs(600)).await;
    assert_eq!(reused["reused"], true, "{reused}");
    let first = mcp
        .call(
            "presenter_worker_install_status",
            json!({"operation_id":completed["operation_id"]}),
        )
        .await;
    assert_eq!(first["snapshot"]["operation"], completed);
    println!(
        "CUDA {} redistributable installed and verified on reuse",
        plan["version"]
    );
    app.shutdown().await.unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "downloads and executes the official Windows Beat This! worker"]
async fn beat_this_latest_release_installs_and_warms_up_through_mcp() {
    let _serial = crate::runtime::CORE_TEST_MUTEX.lock().await;
    let (root, app, mut mcp) = start_worker_acceptance(false).await;
    let inventory = mcp
        .call("presenter_native_inventory", json!({"refresh":true}))
        .await;
    let snapshot = &inventory["snapshot"];
    assert_eq!(snapshot["revision_count"], 0, "{snapshot}");
    assert_eq!(snapshot["authorized_catalog_error"], false, "{snapshot}");
    let model = "beat_this_small1";
    let release = snapshot["authorized_releases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|release| release["model_id"] == model)
        .unwrap();
    let digest = release["manifest_sha256"].as_str().unwrap();
    let selection = json!({"model_id":model,"manifest_sha256":digest,"backend":"cpu"});
    let plan = mcp.call("presenter_native_plan", selection.clone()).await;
    let plan = &plan["snapshot"]["plan"];
    assert_eq!(plan["manifest_sha256"], digest);
    assert_eq!(plan["package_version"], release["vendor"]["version"]);
    assert_eq!(plan["components"].as_array().unwrap().len(), 4);

    let mut install = selection.clone();
    install["action"] = json!("install");
    let installation = mcp.call("presenter_native", install).await;
    let operation = &installation["result"]["result"]["operation_id"];
    assert!(operation.is_string(), "{installation}");
    tokio::time::timeout(Duration::from_secs(180), async {
        let mut after = snapshot["download"]["revision"].as_u64().unwrap();
        loop {
            let change = mcp
                .call(
                    "presenter_wait",
                    json!({
                        "target":"native_download","after_revision":after,"timeout_ms":15000
                    }),
                )
                .await;
            let state = &change["snapshot"];
            if state["timed_out"] == true {
                continue;
            }
            assert_eq!(&state["operation_id"], operation);
            after = state["revision"].as_u64().unwrap();
            if state["succeeded"].is_boolean() {
                assert_eq!(state["phase"], "installed", "{state}");
                assert_eq!(state["succeeded"], true);
                break;
            }
        }
    })
    .await
    .unwrap();

    let installed = mcp.call("presenter_native_inventory", json!({})).await;
    assert_eq!(installed["snapshot"]["revision_count"], 1, "{installed}");
    let mut select = selection;
    select["action"] = json!("select");
    mcp.call("presenter_native", select).await;
    let worker = mcp
        .call(
            "presenter_native",
            json!({
                "action":"activate","model_id":model,"revision":digest
            }),
        )
        .await;
    assert_eq!(worker["result"]["result"]["phase"], "Ready", "{worker}");
    mcp.call(
        "presenter_native",
        json!({"action":"stop","model_id":model,"revision":digest}),
    )
    .await;
    let stopped = mcp.call("presenter_native_inventory", json!({})).await;
    assert!(stopped["snapshot"]["active_worker"].is_null(), "{stopped}");
    println!(
        "{} {} at {digest} installed, Ready, stopped",
        model, plan["package_version"]
    );
    app.shutdown().await.unwrap();
    std::fs::remove_dir_all(root).unwrap();
}
