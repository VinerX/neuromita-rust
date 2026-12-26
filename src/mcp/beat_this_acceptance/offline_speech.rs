//! Explicit opt-in. The fixture is a fresh directory containing only AIData
//! with installed worker packages, runtimes and a VoiceSet for the test actor.
use super::*;
use crate::{
    ai_contract::AiService,
    settings::{SettingsApi, SpeechSettings, TtsBackend},
};

async fn configure(mcp: &mut McpClient, package: &str, model: &str, backend: &str) -> Value {
    let plan = package_plan(mcp, package).await;
    let choice = plan["backends"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["backend"] == backend)
        .expect("fixture backend unavailable");
    let mut args = json!({"package_id":package, "archive_sha256":plan["package"]["sha256"],
        "model_id":model, "backend":backend});
    if matches!(backend, "wgpu" | "cuda") {
        let adapter = choice["adapters"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["device_argument"].is_array())
            .expect("no selectable GPU for worker");
        args["gpu_luid"] = adapter["luid"].clone();
    }
    mcp.call("presenter_worker_execution_save", args).await;
    let saved = package_plan(mcp, package).await;
    let worker = saved["service_installations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["model_id"] == model)
        .expect("missing local model");
    json!({"model_id":model, "implementation":"rust", "source":{"kind":"worker","package_id":worker["package_id"]}})
}

async fn select(mcp: &mut McpClient, model: &Value) {
    mcp.call(
        "presenter_speech_settings",
        json!({"action":"select_model","service":"tts","model":model}),
    )
    .await;
}

async fn check_audio(app: &ApplicationLifecycle, model: &str, rate: u32) {
    let start = std::time::Instant::now();
    wait_for_service_model(app, model, Duration::from_secs(240)).await;
    let ready = start.elapsed();
    let audio = tokio::time::timeout(
        Duration::from_secs(240),
        app.ai_hub_native()
            .unwrap()
            .probe_routed_tts("Проверка синтеза речи.", "worker-check"),
    )
    .await
    .expect("speech worker timed out")
    .unwrap();
    assert!(audio.bytes.len() > 44);
    assert_eq!(&audio.bytes[..4], b"RIFF");
    assert_eq!(
        u32::from_le_bytes(audio.bytes[24..28].try_into().unwrap()),
        rate
    );
    println!(
        "{model} ready {ready:?}, synthesized {:?}, {rate} Hz, {} bytes",
        start.elapsed() - ready,
        audio.bytes.len()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires a disposable offline fixture with Silero v5_ru, RVC v2, F5 RU and a VoiceSet"]
async fn installed_speech_profiles_round_trip_through_mcp() {
    let _serial = crate::runtime::CORE_TEST_MUTEX.lock().await;
    let root = PathBuf::from(
        std::env::var_os("NEUROMITA_TEST_OFFLINE_SPEECH_FIXTURE").expect("isolated worker fixture"),
    );
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
    let ai = root.join("AIData");
    assert!(ai.is_dir());
    let selection: Value =
        serde_json::from_str(&std::env::var("NEUROMITA_TEST_VOICE_SET").unwrap()).unwrap();
    let (app, mut mcp) = open_worker_acceptance(&root, true).await;
    let silero = configure(&mut mcp, "silero-tts", "v5_ru", "flex").await;
    let rvc = configure(&mut mcp, "rvc-v2", "rvc_v2", "cpu").await;
    let f5 = configure(&mut mcp, "f5-tts", "f5_tts_ru", "wgpu").await;
    select(&mut mcp, &silero).await;
    mcp.call(
        "presenter_speech_settings",
        json!({"action":"select_rvc","rvc_model":{
        "model_id":rvc["model_id"],"package_id":rvc["source"]["package_id"]}}),
    )
    .await;
    mcp.call(
        "presenter_speech_settings",
        json!({"action":"select_voice_set","selection":selection}),
    )
    .await;
    mcp.call(
        "presenter_speech_settings",
        json!({"action":"set_voice_conversion","model":silero,"enabled":true}),
    )
    .await;
    let mut prefs = app.presenter().settings.tts.preferences.get();
    prefs.enabled = true;
    prefs.local_auto_load = true;
    prefs.backend = TtsBackend::Local;
    app.presenter().settings.tts.preferences.set(prefs).unwrap();
    check_audio(&app, "v5_ru", 40000).await;
    let before = SettingsApi::snapshot::<SpeechSettings>().unwrap().value;
    select(&mut mcp, &f5).await;
    let reference = fixture_voice_set(
        &root,
        include_bytes!("../../../assets/eval/ru-01.wav"),
        "Он сказал, что создал дверной звонок, работающий от Wi-Fi.",
    );
    mcp.call(
        "presenter_speech_settings",
        json!({"action":"select_voice_set","selection":reference}),
    )
    .await;
    check_audio(&app, "f5_tts_ru", 24000).await;
    select(&mut mcp, &silero).await;
    let after = SettingsApi::snapshot::<SpeechSettings>().unwrap().value;
    assert_eq!(before.voice_set, after.voice_set);
    assert_eq!(before.rvc_model, after.rvc_model);
    assert!(after.rvc_enabled_for(after.model_ref(AiService::Tts).unwrap()));
    check_audio(&app, "v5_ru", 40000).await;
    app.shutdown().await.unwrap();
}
