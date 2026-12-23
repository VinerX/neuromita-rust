//! Tests of the actual standard settings Features without native UI codegen.
#[allow(dead_code)]
#[path = "../src/bin/neuromita-rune/features/knowledge.rs"]
mod knowledge;
#[allow(dead_code)]
#[path = "../src/bin/neuromita-rune/features/mcp.rs"]
mod mcp;
#[allow(dead_code)]
#[path = "../src/bin/neuromita-rune/features/reminders.rs"]
mod reminders;
#[allow(dead_code)]
#[path = "../src/bin/neuromita-rune/features/web.rs"]
mod web;

use knowledge::KnowledgeFeature;
use mcp::{Field, McpFeature};
use neuromita::{
    ai_runtime::AiService,
    generation::ToolSettings,
    mcp::McpStatus,
    reminders::{AmbiguousPolicy, NonexistentPolicy, TimeZoneId},
    settings::{
        HistoryGenerationMode as Mode, HistoryGenerationSettings, McpSettings, RemindersSettings,
    },
};
use reminders::{PolicyEdit, ReminderFeature};
use web::{ToolToggle, WebFeature};

#[test]
fn mcp_exact_baseline_validation_and_ack() {
    let mut feature = McpFeature::default();
    let base = McpSettings::default();
    assert!(feature.observe(&base, ""));
    let epoch = feature.epoch();
    assert!(feature.toggle(epoch, Field::Enabled, false));
    assert!(!feature.toggle(epoch, Field::Enabled, false));
    assert!(
        feature
            .candidate(epoch, "http://0.0.0.0:8766/mcp", &base)
            .is_none()
    );
    let next = feature.candidate(epoch, &base.endpoint, &base).unwrap();
    assert!(next.enabled);
    assert!(feature.observe(&next, &base.endpoint));
    assert!(!feature.dirty(&next.endpoint));
    assert!(!feature.toggle(epoch, Field::Write, false));
}

#[test]
fn mcp_conflict_preserves_draft_and_retires_actions() {
    let mut feature = McpFeature::default();
    let base = McpSettings::default();
    feature.load(&base);
    let old = feature.epoch();
    let external = McpSettings {
        allow_write: true,
        ..base.clone()
    };
    let draft = "http://127.0.0.1:8767/mcp";
    assert!(feature.candidate(old, draft, &external).is_none());
    assert!(!feature.observe(&external, draft));
    assert!(feature.conflict());
    assert!(feature.dirty(draft));
    let conflict = feature.epoch();
    assert_ne!(conflict, old);
    assert!(!feature.observe(&external, draft));
    assert_eq!(feature.epoch(), conflict);
    assert!(!feature.toggle(conflict, Field::Content, false));
    feature.load(&external);
    assert!(feature.checked(Field::Write));
    assert!(!feature.conflict());
    assert!(feature.candidate(conflict, draft, &external).is_none());
}

#[test]
fn mcp_status_dedup_and_interrupt() {
    let mut f = McpFeature::default();
    let status = McpStatus {
        active: true,
        endpoint: "local".into(),
        error: None,
    };
    assert!(f.observe_status(status.clone()));
    assert!(!f.observe_status(status.clone()));
    assert!(f.observe_status(McpStatus {
        error: Some("failed".into()),
        ..status
    }));
    let old = f.epoch();
    f.interrupt();
    assert!(f.status().is_none());
    assert_ne!(old, f.epoch());
}

fn tools() -> ToolSettings {
    let mut t = ToolSettings {
        enabled: true,
        calculator: true,
        max_depth: 4,
        ..Default::default()
    };
    t.web.search_endpoint = Some("https://search.example.com/api".into());
    t.web.reader_allowed_hosts = vec!["docs.example.com".into()];
    t.web.enabled = true;
    t.web.search_enabled = true;
    t.web.reader_enabled = true;
    t
}

#[test]
fn web_config_validation_normalization_and_field_preservation() {
    let mut f = WebFeature::default();
    let base = tools();
    f.load(&base.web);
    let epoch = f.epoch();
    assert!(
        f.candidate(
            epoch,
            &base,
            "http://search.example.com/api",
            "docs.example.com"
        )
        .is_err()
    );
    assert!(f.candidate(epoch, &base, "", "localhost").is_err());
    let current = ToolSettings {
        max_depth: 3,
        calculator: false,
        ..base.clone()
    };
    assert!(!f.observe(&current.web, "", "DOCS.EXAMPLE.COM"));
    let next = f
        .candidate(epoch, &current, "  ", " DOCS.EXAMPLE.COM ")
        .unwrap()
        .unwrap();
    assert!(!next.web.search_enabled);
    assert!(next.web.enabled && next.web.reader_enabled);
    assert_eq!(next.web.reader_allowed_hosts, ["docs.example.com"]);
    assert_eq!(next.max_depth, 3);
    assert!(!next.calculator);
    assert!(f.observe(&next.web, "", "DOCS.EXAMPLE.COM"));
    assert!(!f.dirty("", "docs.example.com"));
    assert!(
        f.candidate(epoch, &next, "https://new.example.com/api", "")
            .unwrap()
            .is_none()
    );
}

#[test]
fn web_configuration_conflict_is_sticky_and_reset_retires() {
    let mut f = WebFeature::default();
    let mut base = tools();
    f.load(&base.web);
    let epoch = f.epoch();
    base.web.reader_allowed_hosts = vec!["new.example.com".into()];
    let draft = "https://other.example.com/api";
    assert!(
        f.candidate(epoch, &base, draft, "docs.example.com")
            .unwrap()
            .is_none()
    );
    assert!(!f.observe(&base.web, draft, "docs.example.com"));
    assert!(f.conflict());
    let conflict = f.epoch();
    assert!(!f.observe(&base.web, draft, "docs.example.com"));
    assert_eq!(f.epoch(), conflict);
    f.load(&base.web);
    assert!(!f.conflict());
    assert!(
        f.candidate(conflict, &base, draft, "docs.example.com")
            .unwrap()
            .is_none()
    );
}

#[test]
fn typed_tool_toggles_preserve_unrelated_values() {
    let base = tools();
    let next = ToolToggle::WebSearch.candidate(&base, true).unwrap();
    assert!(!next.web.search_enabled && next.web.reader_enabled && next.web.enabled);
    assert_eq!(next.calculator, base.calculator);
    assert_eq!(next.max_depth, base.max_depth);
    assert!(ToolToggle::WebSearch.candidate(&next, true).is_none());
    let next = ToolToggle::WebReader.candidate(&next, true).unwrap();
    assert!(!next.web.enabled);
    assert!(
        ToolToggle::WebSearch
            .candidate(
                &ToolSettings {
                    enabled: true,
                    ..Default::default()
                },
                false
            )
            .is_none()
    );
    assert!(
        ToolToggle::Calculator
            .candidate(&ToolSettings::default(), false)
            .is_none()
    );
}

#[test]
fn reminder_conflict_and_exact_reset() {
    let mut f = ReminderFeature::default();
    let mut current = RemindersSettings::initial_profile();
    f.load(&current.timezone);
    let old = f.epoch();
    let draft = "Europe/Moscow";
    assert!(f.candidate(old, &current, "invalid-zone").is_err());
    current.timezone = TimeZoneId::parse("Europe/Amsterdam").unwrap();
    assert!(f.candidate(old, &current, draft).unwrap().is_none());
    assert!(!f.observe(&current.timezone, draft));
    assert!(f.conflict() && f.dirty(draft));
    let conflict = f.epoch();
    assert!(!f.observe(&current.timezone, draft));
    assert_eq!(f.epoch(), conflict);
    f.load(&current.timezone);
    assert!(!f.conflict());
    assert!(f.candidate(conflict, &current, draft).unwrap().is_none());
}

#[test]
fn reminder_save_and_policy_delta_preserve_latest_other_fields() {
    let mut f = ReminderFeature::default();
    let mut current = RemindersSettings::initial_profile();
    f.load(&current.timezone);
    current.enabled = false;
    current.policy.nonexistent = NonexistentPolicy::Reject;
    let next = f
        .candidate(f.epoch(), &current, "Europe/Moscow")
        .unwrap()
        .unwrap();
    assert!(!next.enabled);
    assert_eq!(next.policy, current.policy);
    assert!(f.observe(&next.timezone, "Europe/Moscow"));
    assert!(!f.dirty("Europe/Moscow"));
    let edit = PolicyEdit::Ambiguous {
        observed: AmbiguousPolicy::Earliest,
        desired: AmbiguousPolicy::Latest,
    };
    let edited = edit.candidate(&next).unwrap();
    assert_eq!(edited.timezone, next.timezone);
    assert_eq!(edited.policy.nonexistent, NonexistentPolicy::Reject);
    assert!(edit.candidate(&edited).is_none());
    assert!(
        PolicyEdit::Enabled { observed: false }
            .candidate(&edited)
            .unwrap()
            .enabled
    );
}

#[test]
fn knowledge_restore_and_service_admission() {
    let mut f = KnowledgeFeature::default();
    assert_eq!(f.restore(), Mode::Keyword);
    f.observe(Mode::Fusion);
    f.observe(Mode::Off);
    assert_eq!(f.restore(), Mode::Fusion);
    let current = HistoryGenerationSettings {
        max_results: 7,
        active_messages: 23,
        ..Default::default()
    };
    assert!(KnowledgeFeature::change_mode(current, Mode::Fusion, false).is_none());
    let next = KnowledgeFeature::change_mode(current, Mode::Fusion, true).unwrap();
    assert_eq!(next.max_results, 7);
    assert_eq!(next.active_messages, 23);
    assert!(KnowledgeFeature::change_mode(next, Mode::Off, false).is_some());
    assert!(KnowledgeFeature::service_available(
        AiService::Embedding,
        false
    ));
    assert!(!KnowledgeFeature::service_available(
        AiService::Reranker,
        false
    ));
    assert!(KnowledgeFeature::service_available(
        AiService::Reranker,
        true
    ));
    f.interrupt();
    assert_eq!(f.restore(), Mode::Keyword);
}

#[path = "../src/bin/neuromita-rune/features/standard_controls.rs"]
#[allow(dead_code)]
mod standard_controls;

#[test]
fn minigame_delta_preserves_current_unrelated_fields_and_checks_availability() {
    use neuromita::{presentation::StandardSettingsEdit, settings::AppSettings};
    use standard_controls::{Candidate, ControlEdit, MinigameField};
    let mut current = AppSettings::initial_profile();
    current.minigames.enabled = true;
    current.minigames.chess = true;
    current.minigames.sea_battle = false;
    let edit = ControlEdit::Minigame {
        field: MinigameField::Chess,
        observed: true,
    };
    let Some(Candidate::Standard(StandardSettingsEdit::Minigames(next))) = edit.candidate(&current)
    else {
        panic!("expected minigame delta")
    };
    assert!(!next.chess);
    assert_eq!(next.sea_battle, current.minigames.sea_battle);
    assert_eq!(next.allow_with_unity, current.minigames.allow_with_unity);
    current.minigames = next;
    assert!(edit.candidate(&current).is_none());
    current.minigames.chess = true;
    current.minigames.enabled = false;
    assert!(edit.candidate(&current).is_none());
}

#[test]
fn fresh_profiles_enable_memory_search_and_old_profiles_keep_their_tool_policy() {
    use neuromita::settings::{AppSettings, SettingsTransfer, StoredSettings};

    let mut profile = AppSettings::initial_profile();
    assert_eq!(profile.tools.available_names(), ["memory_search"]);
    assert_eq!(profile.tools.max_depth, 2);
    assert!(profile.reminders.enabled);

    profile.tools.enabled = false;
    let mut stored = serde_json::to_value(StoredSettings {
        revision: 1,
        settings: profile,
    })
    .unwrap();
    let decode = |stored: &serde_json::Value| {
        SettingsTransfer::decode_store(&serde_json::to_vec(stored).unwrap())
            .unwrap()
            .into_stored()
            .settings
            .tools
    };
    assert!(!decode(&stored).enabled);
    stored["settings"]["tools"] = serde_json::json!({"enabled": true, "memory_search": false});
    let opted_out = decode(&stored);
    assert!(opted_out.enabled);
    assert!(!opted_out.memory_search);
    assert!(!opted_out.supports("memory_search"));
    stored["settings"]["tools"] = serde_json::to_value(&opted_out).unwrap();
    assert_eq!(decode(&stored), opted_out);
    stored["settings"]["tools"] = serde_json::json!({"enabled": true});
    assert!(decode(&stored).supports("memory_search"));
    stored["settings"]["tools"]["max_depth"] = serde_json::json!(0);
    assert!(!decode(&stored).supports("memory_search"));
    stored["settings"].as_object_mut().unwrap().remove("tools");
    assert!(!decode(&stored).enabled);
}

#[test]
fn camera_delta_preserves_modes_and_checks_availability() {
    use neuromita::{presentation::StandardSettingsEdit, settings::AppSettings};
    use standard_controls::{Candidate, ControlEdit, GameCameraField};
    let mut current = AppSettings::initial_profile();
    current.capture.game_camera.enabled = true;
    current.capture.game_camera.on_demand = true;
    current.capture.game_camera.continuous = true;
    current.capture.game_camera.frames_to_send = 7;

    let master = ControlEdit::GameCamera {
        field: GameCameraField::Enabled,
        observed: true,
    };
    let Some(Candidate::Standard(StandardSettingsEdit::Capture(next))) = master.candidate(&current)
    else {
        panic!("expected capture delta");
    };
    let mut expected = current.capture.clone();
    expected.game_camera.enabled = false;
    assert_eq!(next, expected);

    let on_demand = ControlEdit::GameCamera {
        field: GameCameraField::OnDemand,
        observed: true,
    };
    let Some(Candidate::Standard(StandardSettingsEdit::Capture(next))) =
        on_demand.candidate(&current)
    else {
        panic!("expected capture delta");
    };
    let mut expected = current.capture.clone();
    expected.game_camera.on_demand = false;
    assert_eq!(next, expected);
    current.capture = next;
    assert!(on_demand.candidate(&current).is_none());
    current.capture.game_camera.on_demand = true;
    current.capture.game_camera.enabled = false;
    assert!(on_demand.candidate(&current).is_none());
}

#[test]
fn chat_presentation_delta_preserves_width_and_timestamp_preference() {
    use neuromita::{
        presentation::StandardSettingsEdit,
        settings::{AppSettings, StructuredDisplayMode},
    };
    use standard_controls::{Candidate, ControlEdit};
    let mut current = AppSettings::initial_profile();
    current.interface.chat_presentation.max_bubble_width = 777;
    current.interface.chat_presentation.show_timestamps = false;
    current.interface.chat_presentation.show_system_messages = true;
    let edit = ControlEdit::ChatSystem { observed: true };
    let Some(Candidate::Standard(StandardSettingsEdit::ChatPresentation(next))) =
        edit.candidate(&current)
    else {
        panic!("expected chat delta")
    };
    assert_eq!(next.max_bubble_width, 777);
    assert!(!next.show_timestamps && !next.show_system_messages);
    current.interface.chat_presentation = next;
    assert!(edit.candidate(&current).is_none());
    current.interface.structured_display = StructuredDisplayMode::Brief;
    assert!(
        ControlEdit::Structured {
            observed: StructuredDisplayMode::Off,
            desired: StructuredDisplayMode::Json
        }
        .candidate(&current)
        .is_none()
    );
    assert!(matches!(
        ControlEdit::Structured {
            observed: StructuredDisplayMode::Brief,
            desired: StructuredDisplayMode::Json
        }
        .candidate(&current),
        Some(Candidate::Structured(StructuredDisplayMode::Json))
    ));
}

#[test]
fn sandbox_game_and_capture_deltas_use_latest_settings() {
    use neuromita::{presentation::StandardSettingsEdit, settings::AppSettings};
    use standard_controls::{Candidate, ControlEdit};
    let mut current = AppSettings::initial_profile();
    current.game_link.enabled = false;
    current.game_link.ignore_requests = true;
    let Some(Candidate::Standard(StandardSettingsEdit::GameLink(next))) =
        (ControlEdit::GameLink { observed: false }).candidate(&current)
    else {
        panic!("expected game link delta")
    };
    assert!(next.enabled && next.ignore_requests);
    current.game_link = next;
    assert!(
        (ControlEdit::GameLink { observed: false })
            .candidate(&current)
            .is_none()
    );
    current.capture.screen_allowed = false;
    current.capture.webcam_allowed = true;
    current.capture.game_camera.frames_to_send = 7;
    let Some(Candidate::Standard(StandardSettingsEdit::Capture(next))) =
        (ControlEdit::Screen { observed: false }).candidate(&current)
    else {
        panic!("expected screen delta")
    };
    let mut expected = current.capture.clone();
    expected.screen_allowed = true;
    assert_eq!(next, expected);
    current.capture = next;
    assert!(
        (ControlEdit::Screen { observed: false })
            .candidate(&current)
            .is_none()
    );
    let Some(Candidate::Standard(StandardSettingsEdit::Capture(next))) =
        (ControlEdit::Webcam { observed: true }).candidate(&current)
    else {
        panic!("expected webcam delta")
    };
    expected.webcam_allowed = false;
    assert_eq!(next, expected);
}

#[test]
fn sandbox_speech_toggles_require_exact_observed_field() {
    use neuromita::settings::AppSettings;
    use standard_controls::{Candidate, ControlEdit};
    let mut current = AppSettings::initial_profile();
    current.speech.asr.enabled = false;
    current.voice.in_launcher = true;
    assert!(matches!(
        (ControlEdit::Asr { observed: false }).candidate(&current),
        Some(Candidate::AsrEnabled(true))
    ));
    assert!(matches!(
        (ControlEdit::ChatVoice { observed: true }).candidate(&current),
        Some(Candidate::VoiceInChat(false))
    ));
    current.speech.asr.enabled = true;
    current.voice.in_launcher = false;
    assert!(
        (ControlEdit::Asr { observed: false })
            .candidate(&current)
            .is_none()
    );
    assert!(
        (ControlEdit::ChatVoice { observed: true })
            .candidate(&current)
            .is_none()
    );
}
