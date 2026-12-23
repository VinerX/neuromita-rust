//! Real dialog owners and Rune TextEdit, with actual Core presenter snapshots (no renderer).
#![cfg(feature = "rune-ui")]
#![allow(dead_code)]
#[path = "../src/bin/neuromita-rune/features/history/mod.rs"]
mod history;
#[path = "../src/bin/neuromita-rune/features/inspector/mod.rs"]
mod inspector;
#[path = "../src/bin/neuromita-rune/features/session.rs"]
mod session;
use history::{HistoryEditor, HistoryIntent, HistoryPending, HistoryReceipt, HistoryRequest};
use inspector::{Effect, InspectorData, Pending, Receipt};
use neuromita::{
    character::CharacterId,
    export_publication::ExportPublication,
    presentation::{ConversationChange, character_inspector::InspectorKind},
    request::UserInput,
};
use uuid::Uuid;

#[test]
fn history_rejects_foreign_and_duplicate_receipts_and_failed_admission() {
    let mut h = HistoryEditor::new(CharacterId::Crazy);
    let initial = h.epoch();
    h.record_request(HistoryRequest::Read(1, None, 0), Err("failed".into()));
    assert_ne!(h.epoch(), initial);
    assert_eq!(h.pending(), None);
    assert_eq!(h.error(), Some("failed"));
    assert!(!h.read_result(1, CharacterId::Crazy, Err("late".into())));
    h.record_request(HistoryRequest::Read(2, None, 0), Ok(()));
    h.record_request(HistoryRequest::Export(3), Ok(()));
    assert_eq!(h.pending(), Some(HistoryPending::Read(2)));
    assert!(!h.read_result(2, CharacterId::Kind, Err("foreign".into())));
    assert!(!h.action_result(
        2,
        CharacterId::Crazy,
        Ok(HistoryReceipt::Exported(ExportPublication::Durable))
    ));
    assert!(h.read_result(2, CharacterId::Crazy, Err("current".into())));
    assert!(!h.read_result(2, CharacterId::Crazy, Err("duplicate".into())));
    assert_eq!(h.error(), Some("current"));
    assert_ne!(h.epoch(), HistoryEditor::new(CharacterId::Crazy).epoch());
}

#[test]
fn inspector_receipt_identity_and_failed_dispatch() {
    let character = CharacterId::Crazy;
    let mut i = InspectorData::new(character, InspectorKind::Variables);
    let t = Uuid::new_v4();
    i.record_request(t, Pending::Read, Err("failed".into()), false);
    assert!(i.ready());
    assert!(matches!(
        i.receipt(t, character, Err("late".into())),
        Effect::Ignored
    ));
    assert_eq!(i.error(), Some("failed"));
    let t = Uuid::new_v4();
    i.record_request(t, Pending::Read, Ok(()), false);
    i.record_request(Uuid::new_v4(), Pending::Export, Ok(()), false);
    assert!(!i.select_kind(InspectorKind::Images));
    assert!(i.search_mut().is_none());
    assert!(matches!(
        i.receipt(t, CharacterId::Kind, Err("foreign".into())),
        Effect::Ignored
    ));
    assert!(matches!(
        i.receipt(Uuid::new_v4(), character, Err("foreign".into())),
        Effect::Ignored
    ));
    assert!(matches!(
        i.receipt(t, character, Ok(Receipt::Image(vec![1]))),
        Effect::Changed
    ));
    assert_eq!(i.error(), Some("Inspector response identity mismatch"));
    assert!(matches!(
        i.receipt(t, character, Err("duplicate".into())),
        Effect::Ignored
    ));
    let t = Uuid::new_v4();
    i.record_request(t, Pending::Export, Ok(()), false);
    assert!(matches!(
        i.receipt(
            t,
            character,
            Ok(Receipt::Exported(ExportPublication::Durable))
        ),
        Effect::Exported
    ));
    assert!(i.exported());
    assert!(!i.select_row(0));
    assert_ne!(
        i.epoch(),
        InspectorData::new(character, InspectorKind::Variables).epoch()
    );
}

async fn start() -> neuromita::app::ApplicationLifecycle {
    use neuromita::{
        app::{ApplicationConfig, ApplicationLifecycle, RuntimeLimits},
        generation::{
            GenerationPreset, ProviderTemplate, ResponseGenerator,
            gemini::{GeminiTemplate, GenerationSettings},
        },
    };
    use std::{num::NonZeroUsize, time::Duration};
    let preset = GenerationPreset::new(ProviderTemplate::Gemini(
        GeminiTemplate::new(
            "http://127.0.0.1:1/v1beta/",
            "test-model",
            "unused-key",
            GenerationSettings::new(0.7, 128, Duration::from_secs(5)).unwrap(),
        )
        .unwrap(),
    ));
    ApplicationLifecycle::start(ApplicationConfig::minimal(
        preset,
        ResponseGenerator::new(Vec::new()).unwrap(),
        RuntimeLimits {
            request_queue: NonZeroUsize::new(4).unwrap(),
            discovery_buffer: NonZeroUsize::new(16).unwrap(),
            character_commands: NonZeroUsize::new(16).unwrap(),
            presenter_updates: NonZeroUsize::new(16).unwrap(),
            retained_finished: NonZeroUsize::new(4).unwrap(),
        },
        "127.0.0.1:0".parse().unwrap(),
    ))
    .await
    .unwrap()
}

#[tokio::test]
async fn real_history_preview_scope_and_exact_operation_and_inspector_export_scope() {
    let app = start().await;
    let presenter = app.presenter();
    let character = CharacterId::Crazy;
    let first = presenter
        .characters
        .observe(character, UserInput::new("first".into()).unwrap())
        .await
        .unwrap();
    let second = presenter
        .characters
        .observe(character, UserInput::new("second".into()).unwrap())
        .await
        .unwrap();
    let mut h = HistoryEditor::new(character);
    h.record_request(HistoryRequest::Read(1, None, 0), Ok(()));
    let page = presenter
        .conversation
        .character_history_page(character, None, 0)
        .await
        .unwrap();
    assert!(h.read_result(1, character, Ok(Box::new(page))));
    let fence = h.fence().unwrap();
    h.select(first);
    let first_epoch = h.epoch();
    h.select(second);
    h.select(first);
    assert!(h.content_mut(first_epoch).is_none());
    let epoch = h.epoch();
    h.content_mut(epoch).unwrap().replace_text("revision");
    let stale = h.content().unwrap().content_revision();
    h.content_mut(epoch).unwrap().replace_text("other");
    h.content_mut(epoch).unwrap().replace_text("revision");
    assert!(h.revise_intent(stale).is_none());
    h.discard(stale);
    assert!(h.dirty());
    let Some(HistoryIntent::Preview(expected_fence, change)) =
        h.revise_intent(h.content().unwrap().content_revision())
    else {
        panic!("revise intent")
    };
    assert_eq!(expected_fence, fence);
    assert!(
        matches!(&change, ConversationChange::ReviseMessage(id, text) if *id == first && text == "revision")
    );
    h.record_request(HistoryRequest::Preview(2, fence, change.clone()), Ok(()));
    let wrong = presenter
        .conversation
        .preview_change(character, ConversationChange::HideMessage(second))
        .await
        .unwrap();
    assert!(h.action_result(2, character, Ok(HistoryReceipt::Preview(Box::new(wrong)))));
    assert!(h.preview().is_none());
    assert_eq!(h.error(), Some("History result identity mismatch"));
    h.record_request(HistoryRequest::Preview(3, fence, change.clone()), Ok(()));
    let preview = presenter
        .conversation
        .preview_change(character, change)
        .await
        .unwrap();
    assert!(h.action_result(3, character, Ok(HistoryReceipt::Preview(Box::new(preview)))));
    assert!(h.content_mut(epoch).is_none());
    assert!(matches!(h.confirm_intent(), Some(HistoryIntent::Apply(_))));
    assert!(h.confirm_intent().is_none());
    h.record_request(HistoryRequest::Apply(4), Ok(()));
    assert!(h.action_result(
        4,
        character,
        Ok(HistoryReceipt::Applied(Err("refresh unavailable".into())))
    ));
    assert!(h.page().is_none());
    assert!(h.browse());
    h.record_request(HistoryRequest::Read(5, Some(fence), 200), Ok(()));
    let page = presenter
        .conversation
        .character_history_page(character, None, 0)
        .await
        .unwrap();
    assert!(h.read_result(5, character, Ok(Box::new(page))));
    assert!(
        h.page().is_none(),
        "wrong page offset cannot replace the projection"
    );
    h.record_request(HistoryRequest::Read(6, None, 0), Ok(()));
    let page = presenter
        .conversation
        .character_history_page(character, None, 0)
        .await
        .unwrap();
    assert!(h.read_result(6, character, Ok(Box::new(page))));
    let old = h.begin_export().unwrap();
    assert!(h.begin_export().is_none());
    h.select(first);
    assert!(!h.export_picker_pending());
    let current = h.begin_export().unwrap();
    assert!(h.finish_export(old, Ok(Some("old.json".into()))).is_none());
    assert!(h.export_picker_pending());
    assert!(matches!(
        h.finish_export(current, Ok(Some("new.json".into()))),
        Some(HistoryIntent::Export(_, _))
    ));
    assert!(
        h.finish_export(current, Ok(Some("duplicate.json".into())))
            .is_none()
    );

    let vars = std::collections::BTreeMap::from([
        ("alpha", serde_json::json!("first")),
        ("beta", serde_json::json!(7)),
    ]);
    let format = "neuromita-user-character-variables";
    let scope = "user_variables_only";
    let bytes = serde_json::to_vec(&(format, 1u32, scope, character, &vars)).unwrap();
    let checksum = ring::digest::digest(&ring::digest::SHA256, &bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let archive = serde_json::to_vec(&serde_json::json!({"format":format,"version":1,"scope":scope,"source_character":character,"variables":vars,"checksum_sha256":checksum})).unwrap();
    let plan = neuromita::api::VariableTransferApi::preview_import(character, &archive)
        .await
        .unwrap();
    neuromita::api::VariableTransferApi::apply_confirmed(
        character,
        plan,
        true,
        &tokio_util::sync::CancellationToken::new(),
    )
    .await
    .unwrap();
    let snapshot = presenter
        .conversation
        .inspect_character_data(character)
        .await
        .unwrap();
    let mut i = InspectorData::new(character, InspectorKind::Variables);
    let t = Uuid::new_v4();
    i.record_request(t, Pending::Read, Ok(()), false);
    assert!(matches!(
        i.receipt(t, character, Ok(Receipt::Snapshot(Box::new(snapshot)))),
        Effect::ResetPreview
    ));
    assert_eq!(i.indices().len(), 2);
    let old_filter = i.filter_text().content_revision();
    i.filter_text_mut().unwrap().replace_text("alpha");
    assert!(!i.apply_filter(old_filter));
    assert!(!i.clear_filter(old_filter));
    assert!(i.apply_filter(i.filter_text().content_revision()));
    assert_eq!(i.indices().len(), 1);
    assert!(i.clear_filter(i.filter_text().content_revision()));
    assert_eq!(i.indices().len(), 2);
    assert!(i.select_row(0));
    i.search_mut().unwrap().replace_text("first");
    i.search_changed();
    assert_eq!(i.selected(), None);
    assert_eq!(i.indices().len(), 1);
    let export = i.begin_export().unwrap();
    assert!(i.begin_export().is_none());
    let Some(inspector::Intent::Export(_, bytes)) =
        i.finish_export(export, Ok(Some("current.json".into())))
    else {
        panic!("expected current export");
    };
    let report: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(report["rows"].as_array().unwrap().len(), 1);
    assert_eq!(report["rows"][0]["name"], "alpha");
    let export = i.begin_export().unwrap();
    i.clear_search();
    i.search_mut().unwrap().replace_text("first");
    i.search_changed();
    let current = i.begin_export().unwrap();
    assert!(
        i.finish_export(export, Ok(Some("retired.json".into())))
            .is_none()
    );
    assert!(i.export_picker_pending());
    assert!(i.finish_export(current, Ok(None)).is_none());
    let export = i.begin_export().unwrap();
    assert!(i.select_kind(InspectorKind::Images));
    assert!(i.select_kind(InspectorKind::Variables));
    assert!(
        i.finish_export(export, Ok(Some("retired-tab.json".into())))
            .is_none()
    );
    assert_eq!(
        i.indices().len(),
        2,
        "tab changes reuse the same authoritative snapshot"
    );
    assert!(i.refresh());
    assert!(i.snapshot().is_none());
    assert!(i.search_mut().is_none());
    app.shutdown().await.unwrap();
}
