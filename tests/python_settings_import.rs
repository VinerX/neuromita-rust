use std::{fs, path::PathBuf};

use neuromita::settings::{
    AppSettings, JsonSettingsRepository, Language, PythonSettingsMigration, PythonUnmappedPolicy,
    SettingsImportFormat, SettingsRepository, SettingsTransferError, StoredSettings, Volume,
};
use serde_json::json;

struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        let path =
            std::env::temp_dir().join(format!("python-settings-import-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn source(value: serde_json::Value) -> Vec<u8> {
    serde_json::to_vec(&value).unwrap()
}

fn baseline() -> StoredSettings {
    let mut settings = AppSettings::initial_profile();
    settings.voice.voice = "existing-rust-voice".to_string();
    settings.interface.hide_private = false;
    StoredSettings {
        revision: 7,
        settings,
    }
}

#[test]
fn python_retry_settings_are_explicit_and_never_silently_clamped() {
    use neuromita::settings::DialogueRetries;
    let mut current = baseline();
    let bytes = source(json!({
        "MODEL_MESSAGE_ATTEMPTS_COUNT": "5", "MODEL_MESSAGE_ATTEMPTS_TIME": "0.201",
        "LLM_MAX_RETRY_DELAY_SECONDS": 120
    }));
    let preview = PythonSettingsMigration.preview(&bytes, &current).unwrap();
    current.settings.dialogue.retries = DialogueRetries {
        attempts: 5,
        fixed_delay: true,
        delay_ms: 201,
        max_delay_ms: 120_000,
    };
    assert_eq!(preview.transfer.stored().settings, current.settings);
    assert!(preview.skipped_keys.is_empty());
    let bytes = source(json!({
        "MODEL_MESSAGE_ATTEMPTS_TIME": 0, "MODEL_MESSAGE_ATTEMPTS_COUNT": 6,
        "LLM_MAX_RETRY_DELAY_SECONDS": "NaN"
    }));
    let preview = PythonSettingsMigration.preview(&bytes, &current).unwrap();
    assert_eq!(preview.skipped_keys.len(), 2);
    current.settings.dialogue.retries.delay_ms = 0;
    assert_eq!(preview.transfer.stored().settings, current.settings);
    for bad in [json!(-1), json!(0.0004), json!(1e12), json!("inf")] {
        let bytes =
            source(json!({"MODEL_MESSAGE_ATTEMPTS_TIME": bad, "MODEL_MESSAGE_ATTEMPTS_COUNT": 1}));
        let preview = PythonSettingsMigration.preview(&bytes, &current).unwrap();
        assert_eq!(preview.skipped_keys, vec!["MODEL_MESSAGE_ATTEMPTS_TIME"]);
        assert_eq!(
            preview.transfer.stored().settings.dialogue.retries.attempts,
            1
        );
    }
}

#[test]
fn python_dialogue_timing_preserves_independent_switches_and_threshold() {
    let current = baseline();
    let bytes = source(json!({
        "CURRENT_STATE_GAP_ENABLED": false, "HISTORY_TIME_GAP_MARKERS": "no",
        "HISTORY_TIME_GAP_MIN_MINUTES": "120"
    }));
    let preview = PythonSettingsMigration.preview(&bytes, &current).unwrap();
    let mut desired = current.settings.clone();
    desired.dialogue.timing = neuromita::settings::DialogueTiming {
        current_gap: false,
        history_markers: false,
        minimum_minutes: 120,
    };
    assert_eq!(preview.transfer.stored().settings, desired);
}

#[test]
fn python_memory_profiles_match_rune_without_activating_forgetting() {
    use neuromita::settings::MemoryProfile;
    let current = baseline();
    for (profile, messages, capacity) in [
        (MemoryProfile::Optimized, 20, 20),
        (MemoryProfile::Balanced, 35, 50),
        (MemoryProfile::Large, 50, 75),
    ] {
        let bytes = source(json!({
            "MEMORY_CAPACITY": capacity.to_string(), "RAG_MAX_RESULTS": capacity,
            "MODEL_MESSAGE_LIMIT": messages
        }));
        let preview = PythonSettingsMigration.preview(&bytes, &current).unwrap();
        let values = &preview.transfer.stored().settings;
        assert_eq!(MemoryProfile::detect(values), Some(profile));
        assert!(!values.memory.auto_forget);
        assert!(
            values.memory.prompt_char_limit >= 2_000 * u32::from(values.memory.prompt_fact_limit)
        );
        let mut manual = current.settings.clone();
        profile.apply(&mut manual);
        assert_eq!(&manual, values);
        manual.memory.prompt_char_limit = 6_000;
        assert_eq!(MemoryProfile::detect(&manual), None);
        profile.apply(&mut manual);
        manual.memory.active_capacity += 1;
        assert_eq!(MemoryProfile::detect(&manual), None);
    }
    let bytes = source(json!({"MEMORY_FORGET_USE_RETRIEVAL": false}));
    let preview = PythonSettingsMigration.preview(&bytes, &current).unwrap();
    let memory = preview.transfer.stored().settings.memory;
    assert!(!memory.forget_use_retrieval);
    assert!(!memory.auto_forget);
    for capacity in [0, 257, 65537] {
        let bytes = source(json!({"MEMORY_CAPACITY":capacity, "CHAT_FONT_SIZE":33}));
        let preview = PythonSettingsMigration.preview(&bytes, &current).unwrap();
        assert_eq!(preview.skipped_keys, ["MEMORY_CAPACITY"]);
        assert_eq!(
            preview.transfer.stored().settings.memory,
            current.settings.memory
        );
    }
}

#[test]
fn python_search_limits_and_voice_switches_preserve_provider_and_retrieval_mode() {
    use neuromita::settings::{HistoryGenerationMode, HistoryQueryRole, HistoryQueryTail};
    let mut current = baseline();
    current.settings.history_generation.mode = HistoryGenerationMode::Fusion;
    current.settings.voice.in_launcher = true;
    for (role, expected) in [
        ("user_only", HistoryQueryRole::Player),
        ("assistant_only", HistoryQueryRole::Assistant),
        ("user_and_assistant", HistoryQueryRole::Conversation),
    ] {
        for master in [true, false] {
            for chat in [true, false] {
                let bytes = source(json!({
                    "RAG_MAX_RESULTS": "8", "RAG_CLIP_MAX_CHARS": 64,
                    "RAG_QUERY_TAIL_MESSAGES": "0", "RAG_QUERY_TAIL_MAX_CHARS": 350,
                    "RAG_QUERY_TAIL_ROLE_FILTER": role, "RAG_ENABLED": false,
                    "RAG_QUERY_EMBED_MODE": "weighted",
                    "USE_VOICEOVER": master, "VOICEOVER_LOCAL_CHAT": chat,
                    "VOICEOVER_METHOD": "TG"
                }));
                let preview = PythonSettingsMigration.preview(&bytes, &current).unwrap();
                assert_eq!(preview.skipped_keys.len(), 3);
                let mut desired = current.settings.clone();
                desired.voice.in_game = master;
                desired.voice.in_launcher = master && chat;
                desired.history_generation.max_results = 8;
                desired.history_generation.max_content_chars = 64;
                desired.history_generation.query_tail = Some(HistoryQueryTail {
                    messages: 0,
                    role: expected,
                    max_chars_per_message: 350,
                });
                assert_eq!(preview.transfer.stored().settings, desired);
            }
        }
    }
    for n in [20, 35, 50, 64] {
        let bytes = source(json!({"MODEL_MESSAGE_LIMIT": n.to_string()}));
        let preview = PythonSettingsMigration.preview(&bytes, &current).unwrap();
        assert_eq!(preview.imported_keys, ["MODEL_MESSAGE_LIMIT"]);
        let history = preview.transfer.stored().settings.history_generation;
        assert_eq!(history.active_messages, n);
        assert!(history.limit_without_retrieval);
        assert_eq!(history.mode, current.settings.history_generation.mode);
    }
    for n in [8, 10, 20, 35, 50, 75] {
        let bytes = source(json!({"RAG_MAX_RESULTS": n.to_string()}));
        let preview = PythonSettingsMigration.preview(&bytes, &current).unwrap();
        assert_eq!(preview.imported_keys, ["RAG_MAX_RESULTS"]);
        assert_eq!(
            preview
                .transfer
                .stored()
                .settings
                .history_generation
                .max_results,
            n
        );
    }
    let concat = source(json!({
        "RAG_QUERY_EMBED_MODE": "concat", "RAG_QUERY_TAIL_MESSAGES": 3,
        "RAG_QUERY_TAIL_ROLE_FILTER": "assistant_only", "RAG_QUERY_TAIL_MAX_CHARS": 18
    }));
    let preview = PythonSettingsMigration.preview(&concat, &current).unwrap();
    assert_eq!(preview.imported_keys, ["RAG_QUERY_TAIL_MESSAGES"]);
    assert_eq!(
        preview
            .transfer
            .stored()
            .settings
            .history_generation
            .query_tail,
        Some(HistoryQueryTail {
            messages: 3,
            ..Default::default()
        })
    );
    let bytes = source(json!({
        "RAG_MAX_RESULTS": 76, "RAG_CLIP_MAX_CHARS": 65536,
        "RAG_QUERY_TAIL_MESSAGES": 256, "RAG_QUERY_TAIL_MAX_CHARS": 0,
        "RAG_QUERY_TAIL_ROLE_FILTER": "unsupported", "CHAT_FONT_SIZE": 33
    }));
    let preview = PythonSettingsMigration.preview(&bytes, &current).unwrap();
    assert_eq!(preview.skipped_keys.len(), 5);
    assert_eq!(
        preview.transfer.stored().settings.history_generation,
        current.settings.history_generation
    );
}

#[test]
fn python_speech_and_continuity_preserve_local_bindings_and_flag_lossy_values() {
    let current = baseline();
    for (mode, expected) in [
        ("radio", "radio"),
        ("ptt", "push_to_talk"),
        ("vad", "continuous"),
    ] {
        let bytes = source(json!({
            "ASR_INPUT_MODE":mode, "MIC_MUTE_WHILE_SPEAKING":"yes",
            "VOICEOVER_LOCAL_CHAT":false, "RAG_CONTINUITY_ENABLED":false,
            "RAG_CONTINUITY_TURNS":"20", "RAG_CONTINUITY_MAX_RECORDS":8,
            "RAG_CONTINUITY_DECAY":0.29, "SILERO_TIME":"15", "TG_MIN_REQUEST_INTERVAL":"0",
            "TG_AUTOCONNECT":true, "NM_TELEGRAM_API_HASH":"private-example",
            "MIC_ACTIVE":true, "RAG_EMBED_MODEL":"uninstalled"
        }));
        let preview = PythonSettingsMigration.preview(&bytes, &current).unwrap();
        assert_eq!(preview.imported_keys.len(), 9);
        assert_eq!(preview.skipped_keys.len(), 4);
        let mut desired = current.settings.clone();
        desired.speech.asr.input_mode = expected.into();
        desired.speech.asr.pause_while_speaking = true;
        desired.voice.in_launcher = false;
        desired.history_generation.continuity.enabled = false;
        desired.history_generation.continuity.turns = 20;
        desired.history_generation.continuity.max_records = 8;
        desired.history_generation.continuity.decay_percent = 29;
        desired.speech.tts.telegram_wait_seconds = 15;
        desired.speech.tts.telegram_interval_seconds = 0;
        assert_eq!(preview.transfer.stored().settings, desired);
    }
    let bytes = source(json!({
        "CHAT_FONT_SIZE":27, "RAG_CONTINUITY_DECAY":"0.825", "RAG_CONTINUITY_TURNS":21,
        "RAG_CONTINUITY_MAX_RECORDS":9, "ASR_INPUT_MODE":"unknown",
        "TG_MIN_REQUEST_INTERVAL":1.5, "SILERO_TIME":0
    }));
    let preview = PythonSettingsMigration.preview(&bytes, &current).unwrap();
    assert_eq!(preview.skipped_keys.len(), 6);
    let mut desired = current.settings.clone();
    desired.interface.font_size = 27;
    assert_eq!(preview.transfer.stored().settings, desired);
}

#[test]
fn preview_overlays_only_confirmed_python_fields_and_lists_omissions() {
    let current = baseline();
    let input = source(json!({
        "LANGUAGE": "EN", "CHAT_FONT_SIZE": 21, "HIDE_PRIVATE": true,
        "VOICEOVER_LOCAL_VOLUME": 42,
        "PROMPT_SET_Crazy": "My Custom Set",
        "LAST_API_PRESET_ID": 17,
        "CHAR_PROVIDER_Crazy": 93,
        "GOOGLE_API_KEY": "not copied or displayed",
        "SCREEN_CAPTURE_QUALITY": "25"
    }));
    let preview = PythonSettingsMigration.preview(&input, &current).unwrap();
    assert_eq!(preview.imported_keys.len(), 6);
    assert_eq!(preview.transfer.stored().settings.capture.jpeg_quality, 25);
    assert_eq!(
        preview
            .transfer
            .stored()
            .settings
            .dialogue
            .image_quality
            .initial,
        25
    );
    assert!(
        preview
            .skipped_keys
            .contains(&"LAST_API_PRESET_ID".to_string())
    );
    assert!(preview.skipped_keys.contains(&"GOOGLE_API_KEY".to_string()));
    assert!(preview.changed);
    let migrated = preview.transfer.stored();
    assert_eq!(migrated.revision, current.revision);
    assert_eq!(migrated.settings.interface.language, Language::English);
    assert_eq!(migrated.settings.interface.font_size, 21);
    assert!(migrated.settings.interface.hide_private);
    assert_eq!(migrated.settings.voice.volume, Volume::new(42).unwrap());
    assert_eq!(
        preview.prompt_sets[&neuromita::character::CharacterId::Crazy].as_deref(),
        Some("My Custom Set")
    );
    assert_eq!(migrated.settings.voice.voice, "existing-rust-voice");
    assert!(
        !String::from_utf8(serde_json::to_vec(migrated).unwrap())
            .unwrap()
            .contains("not copied")
    );
}

#[test]
fn imports_independent_screen_and_camera_encoding_but_not_legacy_device_index() {
    let current = baseline();
    let preview=PythonSettingsMigration.preview(&source(json!({"SCREEN_CAPTURE_INTERVAL":"1.25","CAMERA_CAPTURE_INTERVAL":5.5,"SCREEN_CAPTURE_QUALITY":"25","CAMERA_CAPTURE_QUALITY":70,"SCREEN_CAPTURE_WIDTH":1024,"SCREEN_CAPTURE_HEIGHT":768,"CAMERA_CAPTURE_WIDTH":640,"CAMERA_CAPTURE_HEIGHT":480,"CAMERA_DEVICE":1,"ENABLE_SCREEN_ANALYSIS":true})),&current).unwrap();
    assert_eq!(preview.imported_keys.len(), 8);
    let capture = &preview.transfer.stored().settings.capture;
    assert_eq!(
        (
            capture.interval_ms,
            capture.jpeg_quality,
            capture.screen_size.width,
            capture.screen_size.height
        ),
        (1250, 25, 1024, 768)
    );
    assert_eq!(
        (
            capture.camera.interval_ms,
            capture.camera.jpeg_quality,
            capture.camera.size.width,
            capture.camera.size.height
        ),
        (5500, 70, 640, 480)
    );
    assert!(capture.camera.device_id.is_none());
    assert!(preview.skipped_keys.contains(&"CAMERA_DEVICE".to_owned()));
    assert!(
        preview
            .skipped_keys
            .contains(&"ENABLE_SCREEN_ANALYSIS".to_owned())
    );
    for input in [
        json!({"SCREEN_CAPTURE_INTERVAL":"NaN"}),
        json!({"CAMERA_CAPTURE_INTERVAL":0}),
        json!({"CAMERA_CAPTURE_WIDTH":4097}),
        json!({"SCREEN_CAPTURE_QUALITY":101}),
    ] {
        assert!(
            PythonSettingsMigration
                .preview(&source(input), &current)
                .is_err()
        );
    }
}

#[test]
fn imports_pyqt_chat_presentation_values() {
    let current = baseline();
    let preview=PythonSettingsMigration.preview(&source(json!({"CHAT_MAX_BUBBLE_WIDTH":"0","SHOW_CHAT_TIMESTAMPS":false,"SHOW_SYSTEM_MESSAGES":false})),&current).unwrap();
    assert_eq!(preview.imported_keys.len(), 3);
    assert_eq!(
        preview
            .transfer
            .stored()
            .settings
            .interface
            .chat_presentation,
        neuromita::settings::ChatPresentationSettings {
            max_bubble_width: 0,
            show_timestamps: false,
            show_system_messages: false,
            structured_expanded_by_default: current
                .settings
                .interface
                .chat_presentation
                .structured_expanded_by_default
        }
    );
    for input in [
        json!({"CHAT_MAX_BUBBLE_WIDTH":8193}),
        json!({"SHOW_CHAT_TIMESTAMPS":"invalid"}),
    ] {
        assert!(
            PythonSettingsMigration
                .preview(&source(input), &current)
                .is_err()
        );
    }
}

#[test]
fn imports_explicit_minigame_permissions_without_replacing_other_settings() {
    let current = baseline();
    let preview=PythonSettingsMigration.preview(&source(json!({"ENABLE_GAMES":true,"ALLOW_GAMES_WHEN_CONNECTED":false,"ENABLE_GAME_CHESS":false,"ENABLE_GAME_SEABATTLE":true})),&current).unwrap();
    assert_eq!(preview.imported_keys.len(), 4);
    let mut expected = current.settings.clone();
    expected.minigames = neuromita::settings::MinigameSettings {
        enabled: true,
        allow_with_unity: false,
        chess: false,
        sea_battle: true,
    };
    assert_eq!(preview.transfer.stored().settings, expected);
    assert!(
        PythonSettingsMigration
            .preview(&source(json!({"ENABLE_GAME_CHESS":"invalid"})), &current)
            .is_err()
    );
}

#[test]
fn preview_rejects_malformed_or_invalid_known_values_without_defaults() {
    let current = baseline();
    for input in [
        b"not json".to_vec(),
        source(json!([])),
        source(json!({"LANGUAGE":"DE"})),
        source(json!({"HIDE_PRIVATE":"perhaps"})),
        source(json!({"CHAT_FONT_SIZE":0})),
        source(json!({"CHAT_FONT_SIZE":true})),
        source(json!({"VOICEOVER_LOCAL_VOLUME":125})),
        source(json!({"VOICEOVER_LOCAL_VOLUME":-2})),
        source(json!({"LAST_API_PRESET_ID":3})),
        source(json!({"revision":1,"settings":{}})),
        source(json!({"PROMPT_SET_Crazy":42})),
        br#"{"LANGUAGE":"EN","LANGUAGE":"RU"}"#.to_vec(),
        source(json!({"CHAT_FONT_SIZE":"12.5"})),
    ] {
        assert!(
            PythonSettingsMigration.preview(&input, &current).is_err(),
            "{input:?}"
        );
    }
    assert!(matches!(
        PythonSettingsMigration.preview(b"{", &current),
        Err(SettingsTransferError::MalformedJson(_))
    ));
    assert_eq!(baseline(), current);
}

#[test]
fn offline_import_creates_prewrite_backup_and_is_idempotent() {
    let temp = Directory::new();
    let path = temp.path("user data ура.json");
    let repository = JsonSettingsRepository::new(path.clone());
    let current = baseline();
    repository.save(&current).unwrap();
    let original = fs::read(&path).unwrap();
    let bytes = source(json!({
        "LANGUAGE":"EN", "HIDE_PRIVATE":true, "CHAT_FONT_SIZE":19,
        "LAST_API_PRESET_ID":1234
    }));
    let readonly_preview = repository.preview_python(&bytes).unwrap();
    assert_eq!(readonly_preview.transfer.stored().revision, 7);
    assert_eq!(fs::read(&path).unwrap(), original);
    let receipt = repository.review_python(&bytes).unwrap().1;
    let result = repository.import_python_reviewed(&bytes, &receipt).unwrap();
    assert!(result.preview.changed);
    assert_eq!(result.preview.transfer.stored().revision, 8);
    let backup = result.backup_path.unwrap();
    assert_eq!(fs::read(&backup).unwrap(), original);
    let restored = repository.load().unwrap();
    assert_eq!(restored.revision, 8);
    let after = fs::read(&path).unwrap();
    let receipt = repository.review_python(&bytes).unwrap().1;
    let repeated = repository.import_python_reviewed(&bytes, &receipt).unwrap();
    assert!(!repeated.preview.changed);
    assert!(repeated.backup_path.is_none());
    assert_eq!(fs::read(&path).unwrap(), after);
    assert_eq!(repository.load().unwrap().revision, 8);
}

#[test]
fn invalid_import_and_failed_publication_leave_original_bytes_intact() {
    let temp = Directory::new();
    let path = temp.path("settings.json");
    let repository = JsonSettingsRepository::new(path.clone());
    let current = baseline();
    repository.save(&current).unwrap();
    let before = fs::read(&path).unwrap();
    for input in [
        source(json!({"LANGUAGE":"unsupported"})),
        source(json!({"HIDE_PRIVATE":null})),
        b"{".to_vec(),
    ] {
        assert!(repository.import_python(&input).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
    }
    assert_eq!(repository.load().unwrap(), current);
}

#[test]
fn new_target_uses_declared_initial_profile_and_unrelated_fields_are_not_invented() {
    let temp = Directory::new();
    let path = temp.path("fresh.json");
    let repository = JsonSettingsRepository::new(path.clone());
    let before = fs::read_dir(&temp.0).unwrap().count();
    let input = source(json!({"LANGUAGE":"RU", "HIDE_PRIVATE":false}));
    let preview = repository.preview_python(&input).unwrap();
    assert_eq!(fs::read_dir(&temp.0).unwrap().count(), before);
    assert_eq!(preview.transfer.stored().revision, 0);
    let applied = repository.import_python(&input).unwrap();
    assert!(applied.backup_path.is_none());
    assert_eq!(repository.load().unwrap().revision, 1);
    assert!(!repository.load().unwrap().settings.interface.hide_private);
}

#[test]
fn python_entry_text_values_are_supported_without_coercing_invalid_strings() {
    let current = baseline();
    let bytes = source(
        json!({"CHAT_FONT_SIZE":" 22 ","VOICEOVER_LOCAL_VOLUME":"65","PROMPT_SET_Crazy":null}),
    );
    let preview = PythonSettingsMigration.preview(&bytes, &current).unwrap();
    assert_eq!(preview.transfer.stored().settings.interface.font_size, 22);
    assert_eq!(preview.transfer.stored().settings.voice.volume.get(), 65);
    assert_eq!(
        preview.prompt_sets[&neuromita::character::CharacterId::Crazy],
        None
    );
}

#[test]
fn python_prior_eula_consent_preserved_and_malformed_value_rejected() {
    let current = baseline();
    let preview = PythonSettingsMigration
        .preview(
            &source(json!({
                "EULA_ACCEPTED": true
            })),
            &current,
        )
        .unwrap();
    assert!(preview.transfer.stored().settings.onboarding.eula_accepted);
    assert_eq!(preview.imported_keys, vec!["EULA_ACCEPTED"]);
    assert!(
        PythonSettingsMigration
            .preview(
                &source(json!({
                    "EULA_ACCEPTED": "true"
                })),
                &current
            )
            .is_err()
    );
}

#[test]
fn fresh_target_is_created_even_when_python_values_match_initial_defaults() {
    let temp = Directory::new();
    let path = temp.path("new.json");
    let repository = JsonSettingsRepository::new(path.clone());
    let input = source(json!({"LANGUAGE":"RU"}));
    assert!(repository.preview_python(&input).unwrap().changed);
    let applied = repository.import_python(&input).unwrap();
    assert!(applied.preview.changed);
    assert_eq!(repository.load().unwrap().revision, 1);
    assert!(path.exists());
}

#[test]
fn pr109_unique_flags_merge_into_current_rust_values() {
    let current = baseline();
    let python = source(json!({
        "REMINDERS_ENABLED": "off",
        "VOICE_LANGUAGE": "EN",
        "LOCAL_VOICE_LOAD_LAST": 1,
        "LOCAL_VOICE_INIT_ON_REQUEST": "no",
        "LANGUAGE": "EN",
        "CHAT_FONT_SIZE": "20",
        "VOICEOVER_LOCAL_VOLUME": "33",
        "PROMPT_SET_Crazy": "My Custom Set"
    }));
    let planned = PythonSettingsMigration.preview(&python, &current).unwrap();
    let after = &planned.transfer.stored().settings;
    assert!(!after.reminders.enabled);
    assert_eq!(after.speech.tts.local_language, "en");
    assert!(after.speech.tts.local_auto_load);
    assert!(!after.speech.tts.local_lazy_init);
    assert_eq!(after.voice.volume.get(), 33);
    assert_eq!(after.interface.font_size, 20);
    assert_eq!(
        planned.prompt_sets[&neuromita::character::CharacterId::Crazy].as_deref(),
        Some("My Custom Set")
    );
    assert_eq!(planned.imported_keys.len(), 8);
    assert!(planned.skipped_keys.is_empty());
}

#[test]
fn unknown_fields_are_rejected_by_default_and_never_overwrite() {
    let dir = Directory::new();
    let target = dir.path("settings.json");
    let repo = JsonSettingsRepository::new(target.clone());
    repo.save(&baseline()).unwrap();
    let before = fs::read(&target).unwrap();
    let python = source(json!({"LANGUAGE":"EN", "API_KEY":"private-token"}));
    let preview = repo.preview_python(&python).unwrap();
    assert_eq!(preview.skipped_keys, vec!["API_KEY"]);
    let err = repo.import_python(&python).unwrap_err().to_string();
    assert!(err.contains("API_KEY"));
    assert!(!err.contains("private-token"));
    assert_eq!(fs::read(&target).unwrap(), before);
    let denied = repo.import_python_with_policy(&python, PythonUnmappedPolicy::SkipAfterReview);
    assert!(denied.is_err());
    assert_eq!(fs::read(&target).unwrap(), before);
    let receipt = repo.review_python(&python).unwrap().1;
    let applied = repo.import_python_reviewed(&python, &receipt).unwrap();
    assert!(applied.preview.changed);
    assert_eq!(
        repo.load().unwrap().settings.interface.language,
        Language::English
    );
    assert_eq!(fs::read(applied.backup_path.unwrap()).unwrap(), before);
}

#[test]
fn generic_python_replacement_is_forbidden() {
    let dir = Directory::new();
    let target = dir.path("settings.json");
    let repo = JsonSettingsRepository::new(target.clone());
    repo.save(&baseline()).unwrap();
    let before = fs::read(&target).unwrap();
    assert!(
        repo.import_from(
            SettingsImportFormat::Python,
            &source(json!({"LANGUAGE":"EN"}))
        )
        .is_err()
    );
    assert_eq!(fs::read(target).unwrap(), before);
}

#[test]
fn invalid_new_fields_are_rejected_without_coercing_defaults() {
    let current = baseline();
    for source in [
        source(json!({"REMINDERS_ENABLED": "what"})),
        source(json!({"VOICE_LANGUAGE": "fr"})),
        source(json!({"LOCAL_VOICE_LOAD_LAST": 3})),
        source(json!({"LOCAL_VOICE_INIT_ON_REQUEST": null})),
        source(json!({"EULA_ACCEPTED": "true"})),
    ] {
        assert!(PythonSettingsMigration.preview(&source, &current).is_err());
    }
}

#[test]
fn standalone_receipt_fails_closed_for_source_value_target_and_key_changes() {
    let dir = Directory::new();
    let target = dir.path("settings.json");
    let repo = JsonSettingsRepository::new(target.clone());
    repo.save(&baseline()).unwrap();
    let original = fs::read(&target).unwrap();
    let python = source(json!({"LANGUAGE":"EN", "API_KEY":"secret-one"}));
    let (preview, receipt) = repo.review_python(&python).unwrap();
    assert_eq!(preview.skipped_keys, vec!["API_KEY"]);
    assert_eq!(receipt.skipped_keys, vec!["API_KEY"]);

    let source_changed = source(json!({"LANGUAGE":"EN", "API_KEY":"secret-two"}));
    assert!(
        repo.import_python_reviewed(&source_changed, &receipt)
            .is_err()
    );
    assert_eq!(fs::read(&target).unwrap(), original);

    let more_unknown = source(json!({"LANGUAGE":"EN", "API_KEY":"secret-one", "EXTRA":42}));
    assert!(
        repo.import_python_reviewed(&more_unknown, &receipt)
            .is_err()
    );
    assert_eq!(fs::read(&target).unwrap(), original);

    let mut invalid_approval = receipt.clone();
    invalid_approval.skipped_keys = vec!["NOT_A_PYTHON_KEY".into()];
    assert!(
        repo.import_python_reviewed(&python, &invalid_approval)
            .is_err()
    );
    assert_eq!(fs::read(&target).unwrap(), original);

    let mut active = repo.load().unwrap();
    active.settings.interface.hide_private = !active.settings.interface.hide_private;
    repo.save(&active).unwrap();
    let modified = fs::read(&target).unwrap();
    assert!(repo.import_python_reviewed(&python, &receipt).is_err());
    assert_eq!(fs::read(&target).unwrap(), modified);
    assert!(
        fs::read_dir(&dir.0)
            .unwrap()
            .filter_map(Result::ok)
            .all(|entry| !entry
                .file_name()
                .to_string_lossy()
                .contains("pre-python-import"))
    );
}

#[test]
fn standalone_receipt_distinguishes_absent_target_from_installed_profile() {
    let dir = Directory::new();
    let target = dir.path("new-settings.json");
    let repo = JsonSettingsRepository::new(target.clone());
    let source = source(json!({"LANGUAGE":"EN", "UNKNOWN_FIELD":"not-imported"}));
    let (_, receipt) = repo.review_python(&source).unwrap();
    assert!(receipt.target_settings_sha256.is_none());
    repo.save(&baseline()).unwrap();
    let preserved = fs::read(&target).unwrap();
    assert!(repo.import_python_reviewed(&source, &receipt).is_err());
    assert_eq!(fs::read(&target).unwrap(), preserved);
}

#[test]
fn standalone_receipt_prevents_first_install_loss_on_bad_source_or_unknown_list() {
    let dir = Directory::new();
    let target = dir.path("new.json");
    let repo = JsonSettingsRepository::new(target.clone());
    let source = source(json!({"LANGUAGE":"EN", "UNSUPPORTED":"secret"}));
    let (_, receipt) = repo.review_python(&source).unwrap();
    let mut invalid = receipt.clone();
    invalid.skipped_keys.clear();
    assert!(repo.import_python_reviewed(&source, &invalid).is_err());
    assert!(!target.exists());
    assert!(repo.import_python_reviewed(b"{", &receipt).is_err());
    assert!(!target.exists());
    let installed = repo.import_python_reviewed(&source, &receipt).unwrap();
    assert!(installed.preview.changed);
    assert!(installed.backup_path.is_none());
    let actual = repo.load().unwrap();
    assert_eq!(actual.revision, 1);
    assert_eq!(actual.settings.interface.language, Language::English);
}

#[test]
fn parallel_standalone_imports_cannot_reuse_the_same_receipt() {
    let dir = Directory::new();
    let path = dir.path("settings.json");
    let repo = JsonSettingsRepository::new(path.clone());
    repo.save(&baseline()).unwrap();
    let input = source(json!({"LANGUAGE":"EN", "UNMAPPED":"private"}));
    let receipt = repo.review_python(&input).unwrap().1;
    let start = std::sync::Arc::new(std::sync::Barrier::new(3));
    let handles = (0..2)
        .map(|_| {
            let path = path.clone();
            let input = input.clone();
            let receipt = receipt.clone();
            let start = start.clone();
            std::thread::spawn(move || {
                start.wait();
                JsonSettingsRepository::new(path)
                    .import_python_reviewed(&input, &receipt)
                    .is_ok()
            })
        })
        .collect::<Vec<_>>();
    start.wait();
    let results = handles
        .into_iter()
        .map(|h| h.join().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(results.iter().filter(|&&ok| ok).count(), 1);
    assert_eq!(
        JsonSettingsRepository::new(path).load().unwrap().revision,
        8
    );
}
