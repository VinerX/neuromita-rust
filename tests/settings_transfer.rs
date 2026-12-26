use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
};

use neuromita::settings::{
    AppSettings, JsonSettingsRepository, SettingsError, SettingsRepository, SettingsTransfer,
    SettingsTransferError, StoredSettings, Volume,
};
use uuid::Uuid;

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new() -> Self {
        let path =
            std::env::temp_dir().join(format!("neuromita-settings-transfer-{}", Uuid::new_v4()));
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }
    fn path(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn stored(revision: u64, volume: u8) -> StoredSettings {
    let mut settings = AppSettings::initial_profile();
    settings.voice.volume = Volume::new(volume).unwrap();
    StoredSettings { revision, settings }
}

fn settings_json(volume: u32) -> String {
    let mut settings = serde_json::to_value(AppSettings::initial_profile()).unwrap();
    settings["voice"]["volume"] = serde_json::json!(volume);
    serde_json::to_string(&settings).unwrap()
}

fn envelope(_schema: u32, revision: u64, settings: &str) -> String {
    format!("{{\"revision\":{revision},\"settings\":{settings}}}")
}

fn complete(schema: u32, revision: u64) -> String {
    envelope(schema, revision, &settings_json(80))
}

fn temporary_files(directory: &Path) -> Vec<PathBuf> {
    fs::read_dir(directory)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(".tmp"))
        })
        .collect()
}

#[test]
fn profile_copy_preserves_an_existing_destination_and_retries_in_a_new_file() {
    let directory = TempDir::new();
    let existing = directory.path("existing.json");
    let copy = directory.path("copy.json");
    let transfer = SettingsTransfer::with_requirements(stored(7, 42)).unwrap();
    fs::write(&existing, b"preserve").unwrap();
    assert!(transfer.save_profile_copy(&existing).is_err());
    assert_eq!(fs::read(&existing).unwrap(), b"preserve");
    assert!(temporary_files(&directory.path).is_empty());
    transfer.save_profile_copy(&copy).unwrap();
    let bytes = fs::read(&copy).unwrap();
    assert_eq!(bytes, transfer.encode().unwrap());
    assert_eq!(SettingsTransfer::decode(&bytes).unwrap(), transfer);
}

#[test]
fn export_is_a_complete_canonical_envelope() {
    let directory = TempDir::new();
    let store_path = directory.path("store.json");
    let store = JsonSettingsRepository::new(store_path.clone());
    let settings = stored(12, 42);
    store.save(&settings).unwrap();

    let backup_path = directory.path("backup.json");
    let transfer = store.export_to(&backup_path).unwrap();
    assert_eq!(transfer.stored(), &settings);

    let backup = fs::read(&backup_path).unwrap();
    let document: serde_json::Value = serde_json::from_slice(&backup).unwrap();
    assert_eq!(document["revision"], 12);
    assert_eq!(document["preferences"]["voice"]["volume"], 42);
    assert!(document.get("settings").is_none());
    assert!(document.get("requirements").is_none());
    for name in [
        "mcp",
        "native_workers",
        "native_knowledge",
        "device_id",
        "tensorrt",
        "media_root",
        "sources",
        "webcam_allowed",
        "desktop_allowed",
        "desktop_watch_allowed",
    ] {
        assert!(!String::from_utf8_lossy(&backup).contains(&format!("\"{name}\"")));
        let mut injected = document.clone();
        injected["preferences"][name] = serde_json::json!({});
        assert!(
            store
                .import(&serde_json::to_vec(&injected).unwrap())
                .is_err()
        );
        assert_eq!(store.load().unwrap(), settings);
    }
    assert!(store.import(&fs::read(&store_path).unwrap()).is_err());
    store.export_to(&directory.path("backup-2.json")).unwrap();
    assert_eq!(
        fs::read(directory.path("backup-2.json")).unwrap(),
        backup,
        "export is deterministic"
    );
    assert_eq!(
        SettingsTransfer::decode(&backup).unwrap().stored(),
        &settings
    );
}

#[test]
fn model_memory_settings_roundtrip_and_reject_invalid_threshold() {
    use neuromita::{generation::ModelMemoryAddPolicy, settings::MemorySettings};

    let initial = AppSettings::initial_profile();
    assert_eq!(initial.memory, MemorySettings::default());
    assert_eq!(
        initial.memory.model_add_policy(),
        ModelMemoryAddPolicy::Ordinary
    );
    let mut enabled = initial.memory;
    enabled.model_add_dedup_enabled = true;
    assert_eq!(
        enabled.model_add_policy(),
        ModelMemoryAddPolicy::Lexical {
            threshold_per_mille: 800,
        }
    );

    let mut legacy = serde_json::to_value(&initial).unwrap();
    legacy.as_object_mut().unwrap().remove("memory");
    let decoded: AppSettings = serde_json::from_value(legacy).unwrap();
    assert_eq!(decoded.memory, MemorySettings::default());

    let mut disabled = decoded;
    disabled.memory.model_add_dedup_enabled = false;
    assert_eq!(
        disabled.memory.model_add_policy(),
        ModelMemoryAddPolicy::Ordinary
    );
    let store = StoredSettings {
        revision: 8,
        settings: disabled,
    };
    let bytes = SettingsTransfer::new(store.clone())
        .unwrap()
        .encode_store()
        .unwrap();
    assert_eq!(
        SettingsTransfer::decode_store(&bytes).unwrap().stored(),
        &store
    );

    for threshold in [0, 499, 1001, u16::MAX] {
        let mut invalid = store.clone();
        invalid.settings.memory.threshold_per_mille = threshold;
        assert!(matches!(
            SettingsTransfer::new(invalid),
            Err(SettingsTransferError::InvalidValue(_))
        ));
    }
}

#[test]
fn import_applies_portable_preferences_idempotently() {
    let directory = TempDir::new();
    let backup = directory.path("backup.json");
    JsonSettingsRepository::new(directory.path("source.json"))
        .save(&stored(9, 33))
        .unwrap();
    JsonSettingsRepository::new(directory.path("source.json"))
        .export_to(&backup)
        .unwrap();

    let destination_path = directory.path("destination.json");
    let destination = JsonSettingsRepository::new(destination_path.clone());
    destination.save(&stored(3, 70)).unwrap();

    let bytes = fs::read(&backup).unwrap();
    let imported = destination.import(&bytes).unwrap();
    assert_eq!(imported.stored().revision, 9);
    assert_eq!(destination.load().unwrap(), stored(9, 33));
    let first = fs::read(&destination_path).unwrap();
    assert_ne!(first, bytes);

    destination.import(&bytes).unwrap();
    assert_eq!(fs::read(&destination_path).unwrap(), first);
    assert_eq!(destination.load().unwrap().revision, 9);
}

#[test]
fn decode_classifies_strict_rejections() {
    let current = envelope(0, 4, &settings_json(80));
    assert!(SettingsTransfer::decode_store(current.as_bytes()).is_ok());
    assert!(matches!(
        SettingsTransfer::decode_store(b"not json"),
        Err(SettingsTransferError::MalformedJson(_))
    ));
    assert!(matches!(
        SettingsTransfer::decode_store(br#"{"volume":80}"#),
        Err(SettingsTransferError::NotFullSettingsTransfer(_))
    ));
    assert!(matches!(
        SettingsTransfer::decode_store(br#"{"revision":1}"#),
        Err(SettingsTransferError::NotFullSettingsTransfer(_))
    ));
    let historical = current.replacen("{", "{\"schema_version\":4,", 1);
    assert!(matches!(
        SettingsTransfer::decode_store(historical.as_bytes()),
        Err(SettingsTransferError::InvalidEnvelope(_))
    ));
    let duplicate = current.replacen("\"revision\":4", "\"revision\":4,\"revision\":5", 1);
    assert!(matches!(
        SettingsTransfer::decode_store(duplicate.as_bytes()),
        Err(SettingsTransferError::InvalidEnvelope(_))
    ));
    for broken in [
        current.replace("\"voice\":{", "\"voice\":{\"pitch\":1,"),
        current.replace("\"volume\":80", "\"volume\":101"),
        current.replace("\"volume\":80", "\"volume\":\"80\""),
        envelope(0, 4, "{}"),
    ] {
        assert!(
            SettingsTransfer::decode_store(broken.as_bytes()).is_err(),
            "{broken}"
        );
    }
}

#[test]
fn retired_speech_ids_are_normalized_only_at_the_document_boundary() {
    use neuromita::{ai_runtime::AiService, settings::SpeechModelReference};
    use serde_json::json;
    let mut store = stored(17, 40);
    let asr = SpeechModelReference::rust("whisper", "a".repeat(64));
    let tts = SpeechModelReference::rust("silero", "b".repeat(64));
    store
        .settings
        .speech
        .select_model(AiService::Asr, Some(asr.clone()))
        .unwrap();
    store
        .settings
        .speech
        .select_model(AiService::Tts, Some(tts.clone()))
        .unwrap();
    store.settings.speech.asr.enabled = true;
    store
        .settings
        .speech
        .asr
        .model_languages
        .insert("whisper".into(), "en".into());
    let canonical = serde_json::to_value(&store).unwrap();
    assert!(
        canonical["settings"]["speech"]["asr"]
            .get("recognizer_id")
            .is_none()
    );
    assert!(
        canonical["settings"]["speech"]["tts"]
            .get("local_model_id")
            .is_none()
    );
    let mut previous = canonical.clone();
    previous["settings"]["speech"]["asr"]["recognizer_id"] = json!("whisper");
    previous["settings"]["speech"]["tts"]["local_model_id"] = json!("silero");
    let bytes = serde_json::to_vec(&previous).unwrap();
    let migrated = SettingsTransfer::decode_store(&bytes).unwrap();
    assert_eq!(migrated.stored(), &store);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&migrated.encode_store().unwrap()).unwrap(),
        canonical
    );
    let directory = TempDir::new();
    let path = directory.path("settings.json");
    fs::write(&path, &bytes).unwrap();
    let repository = JsonSettingsRepository::new(path.clone());
    assert_eq!(repository.load().unwrap(), store);
    assert_eq!(
        fs::read(&path).unwrap(),
        bytes,
        "load never writes the previous document"
    );
    repository.save(&store).unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(&path).unwrap()).unwrap(),
        canonical
    );

    let duplicate = String::from_utf8(bytes).unwrap().replacen(
        "\"recognizer_id\":\"whisper\"",
        "\"recognizer_id\":\"whisper\",\"recognizer_id\":\"whisper\"",
        1,
    );
    assert!(matches!(
        SettingsTransfer::decode_store(duplicate.as_bytes()),
        Err(SettingsTransferError::InvalidEnvelope(_))
    ));
    previous["settings"]["speech"]["asr"]["recognizer_id"] = json!("different");
    assert!(matches!(
        SettingsTransfer::decode_store(&serde_json::to_vec(&previous).unwrap()),
        Err(SettingsTransferError::InvalidValue(_))
    ));
    previous["settings"]["speech"]["asr"]["recognizer_id"] = json!(42);
    assert!(SettingsTransfer::decode_store(&serde_json::to_vec(&previous).unwrap()).is_err());
    previous["settings"]["speech"]["asr"]["recognizer_id"] = json!("whisper");
    previous["settings"]["speech"]["asr"]["unexpected"] = json!(true);
    assert!(matches!(
        SettingsTransfer::decode_store(&serde_json::to_vec(&previous).unwrap()),
        Err(SettingsTransferError::InvalidEnvelope(_))
    ));
}

#[test]
fn untyped_legacy_speech_id_never_activates_or_infers_a_worker() {
    use neuromita::ai_runtime::AiService;
    use serde_json::json;
    let store = stored(18, 40);
    let mut previous = serde_json::to_value(&store).unwrap();
    previous["settings"]["speech"]["asr"]["recognizer_id"] = json!("whisper");
    previous["settings"]["speech"]["tts"]["local_model_id"] = json!("silero");
    previous["settings"]["speech"]["asr"]["model_languages"]["whisper"] = json!("en");
    let migrated = SettingsTransfer::decode_store(&serde_json::to_vec(&previous).unwrap()).unwrap();
    let speech = &migrated.stored().settings.speech;
    assert_eq!(speech.model_for(AiService::Asr), None);
    assert_eq!(speech.model_for(AiService::Tts), None);
    assert_eq!(
        speech
            .asr
            .model_languages
            .get("whisper")
            .map(String::as_str),
        Some("en")
    );
    previous["settings"]["speech"]["asr"]["enabled"] = json!(true);
    assert!(matches!(
        SettingsTransfer::decode_store(&serde_json::to_vec(&previous).unwrap()),
        Err(SettingsTransferError::InvalidValue(_))
    ));
}

#[cfg(windows)]
#[test]
fn locked_destination_preserves_bytes_and_succeeds_after_unlock() {
    use std::os::windows::fs::OpenOptionsExt;

    let directory = TempDir::new();
    let store_path = directory.path("store.json");
    let store = JsonSettingsRepository::new(store_path.clone());
    store.save(&stored(1, 40)).unwrap();
    let before = fs::read(&store_path).unwrap();

    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&store_path)
        .unwrap();
    assert!(store.save(&stored(2, 41)).is_err());
    assert!(
        store
            .import(&serde_json::to_vec(&stored(2, 41)).unwrap())
            .is_err()
    );
    drop(lock);

    assert_eq!(fs::read(&store_path).unwrap(), before);
    assert!(temporary_files(&directory.path).is_empty());
    store.save(&stored(2, 41)).unwrap();
    assert_eq!(store.load().unwrap(), stored(2, 41));
    assert!(temporary_files(&directory.path).is_empty());
}

#[test]
fn invalid_imports_leave_the_destination_untouched() {
    let directory = TempDir::new();
    let destination_path = directory.path("store.json");
    let destination = JsonSettingsRepository::new(destination_path.clone());
    destination.save(&stored(5, 60)).unwrap();
    let before = fs::read(&destination_path).unwrap();

    let valid = complete(0, 5);
    let fixtures = [
        valid.replacen("{", "{\"schema_version\":5,", 1),
        valid.replace("\"volume\":80", "\"volume\":101"),
        valid.replace("\"voice\":{", "\"voice\":{\"pitch\":1,"),
        valid.replacen("\"revision\":5", "\"revision\":5,\"revision\":6", 1),
        "{\"volume\":80}".to_owned(),
        "{\"revision\":5,".to_owned(),
    ];
    for fixture in fixtures {
        assert!(
            destination.import(fixture.as_bytes()).is_err(),
            "import must fail for {fixture}"
        );
        assert_eq!(fs::read(&destination_path).unwrap(), before);
        assert!(temporary_files(&directory.path).is_empty());
    }
    assert_eq!(destination.load().unwrap(), stored(5, 60));
}

#[test]
fn interrupted_save_orphan_is_ignored_and_preserved() {
    let directory = TempDir::new();
    let store_path = directory.path("store.json");
    let store = JsonSettingsRepository::new(store_path.clone());
    store.save(&stored(1, 80)).unwrap();

    let orphan = directory.path("store.json.deadbeef.tmp");
    fs::write(&orphan, br#"{"schema_version":2,"revision"#).unwrap();
    assert_eq!(store.load().unwrap(), stored(1, 80));

    store.save(&stored(2, 20)).unwrap();
    assert_eq!(store.load().unwrap(), stored(2, 20));
    assert_eq!(
        fs::read(&orphan).unwrap(),
        br#"{"schema_version":2,"revision"#
    );
    assert_eq!(temporary_files(&directory.path), vec![orphan]);
}

#[test]
fn replacement_failure_preserves_destination_then_saves_succeed() {
    let directory = TempDir::new();
    let destination_path = directory.path("store.json");
    let destination = JsonSettingsRepository::new(destination_path.clone());
    fs::create_dir(&destination_path).unwrap();
    let marker = destination_path.join("marker");
    fs::write(&marker, "keep").unwrap();

    assert!(destination.save(&stored(1, 50)).is_err());
    assert_eq!(fs::read_to_string(&marker).unwrap(), "keep");
    assert!(temporary_files(&directory.path).is_empty());

    let source = JsonSettingsRepository::new(directory.path("source.json"));
    source.save(&stored(1, 50)).unwrap();
    assert!(
        source.export_to(&destination_path).is_err(),
        "export must not replace a directory"
    );
    assert_eq!(fs::read_to_string(&marker).unwrap(), "keep");
    assert!(temporary_files(&directory.path).is_empty());
    assert_eq!(source.load().unwrap(), stored(1, 50));

    fs::remove_file(&marker).unwrap();
    fs::remove_dir(&destination_path).unwrap();
    destination.save(&stored(2, 51)).unwrap();
    destination.save(&stored(3, 52)).unwrap();
    assert_eq!(destination.load().unwrap(), stored(3, 52));
    assert!(temporary_files(&directory.path).is_empty());
}

#[test]
fn repository_save_rejects_invalid_settings_without_writing() {
    let directory = TempDir::new();
    let store_path = directory.path("store.json");
    let store = JsonSettingsRepository::new(store_path.clone());
    store.save(&stored(1, 80)).unwrap();
    let before = fs::read(&store_path).unwrap();

    let mut invalid = stored(2, 81);
    invalid.settings.voice.voice.clear();
    assert!(matches!(
        store.save(&invalid),
        Err(SettingsError::Validation(_))
    ));
    assert_eq!(fs::read(&store_path).unwrap(), before);

    assert_eq!(fs::read(&store_path).unwrap(), before);
    assert!(temporary_files(&directory.path).is_empty());
}

#[test]
fn load_rejects_future_foreign_and_duplicate_documents() {
    let directory = TempDir::new();
    let store_path = directory.path("store.json");
    let store = JsonSettingsRepository::new(store_path.clone());
    let valid = complete(0, 1);
    let fixtures = [
        valid.replacen("{", "{\"schema_version\":5,", 1),
        valid.replace("\"voice\":{", "\"voice\":{\"pitch\":1,"),
        valid.replacen("\"revision\":1", "\"revision\":1,\"revision\":2", 1),
        "{\"revision\":1}".to_owned(),
    ];
    for fixture in fixtures {
        fs::write(&store_path, &fixture).unwrap();
        assert!(
            matches!(store.load(), Err(SettingsError::Storage(_))),
            "load must reject {fixture}"
        );
    }
}

#[test]
fn concurrent_writers_publish_whole_documents_only() {
    let directory = TempDir::new();
    let store_path = directory.path("store.json");
    let first = JsonSettingsRepository::new(store_path.clone());
    let second = JsonSettingsRepository::new(store_path.clone());
    let left = stored(10, 11);
    let right = stored(20, 22);
    let left = Arc::new(left);
    let right = Arc::new(right);

    let left_thread = {
        let left = Arc::clone(&left);
        thread::spawn(move || {
            (0..10)
                .map(|_| first.save(&left).is_ok())
                .collect::<Vec<_>>()
        })
    };
    let right_thread = {
        let right = Arc::clone(&right);
        thread::spawn(move || {
            (0..10)
                .map(|_| second.save(&right).is_ok())
                .collect::<Vec<_>>()
        })
    };
    let left_results = left_thread.join().unwrap();
    let right_results = right_thread.join().unwrap();
    // Writers may fail fast while the other owner holds the portable-root lease.
    assert!(
        left_results
            .iter()
            .chain(&right_results)
            .any(|saved| *saved)
    );

    let final_store = JsonSettingsRepository::new(store_path);
    let loaded = final_store.load().unwrap();
    assert!(
        loaded == *left || loaded == *right,
        "destination must be exactly one complete document"
    );
    assert!(temporary_files(&directory.path).is_empty());
}
