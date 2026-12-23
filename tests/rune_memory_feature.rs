//! The real memory editor with Rune's TextEdit and presenter-owned memory snapshots, no renderer.
#![cfg(feature = "rune-ui")]
#![allow(dead_code, unused_imports)]

#[path = "../src/bin/desktop-common"]
mod desktop_common {
    pub mod contracts;
}
#[path = "../src/bin/neuromita-rune/features/memory/mod.rs"]
mod editor;
#[path = "../src/bin/neuromita-rune/features/session.rs"]
mod session;

use editor::{MemoryEditor, MemoryObservation, MemoryReceipt, MemoryReceiptKind, Operation};
use neuromita::{
    character::CharacterId,
    export_publication::ExportPublication,
    memory::{MemoryCommand, MemoryPriority, MemoryState},
    presentation::{MemoryListPage, MemoryListQuery},
};
use uuid::Uuid;

#[test]
fn receipts_are_typed_one_shot_and_character_scoped() {
    let mut editor = MemoryEditor::new(CharacterId::Crazy);
    let before = editor.epoch();
    let ticket = Uuid::new_v4();
    editor.record_request(ticket, MemoryReceiptKind::Page, Ok(()));
    assert_ne!(before, editor.epoch());
    assert!(editor.pending());
    assert_eq!(
        editor.finish_request(ticket, CharacterId::Kind, Err("foreign".into())),
        MemoryObservation::Ignored
    );
    assert_eq!(
        editor.finish_request(
            Uuid::new_v4(),
            CharacterId::Crazy,
            Err("foreign ticket".into())
        ),
        MemoryObservation::Ignored
    );
    assert!(editor.pending());
    assert_eq!(
        editor.finish_request(
            ticket,
            CharacterId::Crazy,
            Ok(MemoryReceipt::Exported(ExportPublication::Durable))
        ),
        MemoryObservation::Changed
    );
    assert_eq!(editor.error(), Some("Memory result identity mismatch"));
    assert!(!editor.pending());
    assert!(!editor.exported());
    assert_eq!(
        editor.finish_request(ticket, CharacterId::Crazy, Err("duplicate".into())),
        MemoryObservation::Ignored
    );
    let reopened = MemoryEditor::new(CharacterId::Crazy);
    assert_ne!(editor.epoch(), reopened.epoch());
}

#[test]
fn failed_dispatch_never_creates_pending_operation() {
    let mut editor = MemoryEditor::new(CharacterId::Crazy);
    let before = editor.epoch();
    let ticket = Uuid::new_v4();
    editor.record_request(
        ticket,
        MemoryReceiptKind::Page,
        Err("transport failed".into()),
    );
    assert_ne!(before, editor.epoch());
    assert!(!editor.pending());
    assert_eq!(editor.error(), Some("transport failed"));
    assert_eq!(
        editor.finish_request(ticket, CharacterId::Crazy, Err("late".into())),
        MemoryObservation::Ignored
    );
    editor.select(None);
    assert!(
        editor.draft().is_none(),
        "a draft must have a loaded snapshot"
    );
    assert!(editor.content_mut().is_none());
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
async fn record_confirmation_and_recall_are_scoped_to_the_actual_snapshot_and_draft() {
    let app = start().await;
    let presenter = &app.presenter().characters;
    let character = CharacterId::Crazy;
    let before = presenter.memories(character).await.unwrap();
    let snapshot = presenter
        .edit_memories(
            character,
            before,
            vec![
                MemoryCommand::Add {
                    priority: MemoryPriority::Normal,
                    content: "first record".into(),
                },
                MemoryCommand::Add {
                    priority: MemoryPriority::Normal,
                    content: "second record".into(),
                },
            ],
        )
        .await
        .unwrap()
        .snapshot;
    let first = snapshot
        .records()
        .iter()
        .find(|r| r.content == "first record")
        .unwrap()
        .id;
    let second = snapshot
        .records()
        .iter()
        .find(|r| r.content == "second record")
        .unwrap()
        .id;
    let mut editor = MemoryEditor::new(character);
    let ticket = Uuid::new_v4();
    editor.record_request(ticket, MemoryReceiptKind::Page, Ok(()));
    let page = MemoryListPage::from_snapshot(snapshot.clone(), MemoryListQuery::default()).unwrap();
    assert_eq!(
        editor.finish_request(ticket, character, Ok(MemoryReceipt::Page(Box::new(page)))),
        MemoryObservation::Page
    );
    editor.search_mut().unwrap().replace_text("first");
    let stale_search = editor.search().content_revision();
    editor.search_mut().unwrap().replace_text("second");
    let original_epoch = editor.epoch();
    editor.paginate(0, Some(stale_search));
    assert_eq!(editor.epoch(), original_epoch);
    editor.paginate(0, Some(editor.search().content_revision()));
    assert_eq!(editor.page().unwrap().records().len(), 1);
    assert_eq!(editor.page().unwrap().records()[0].id, second);
    editor.search_mut().unwrap().replace_text("");
    editor.paginate(0, Some(editor.search().content_revision()));
    editor.toggle_maintenance();
    editor.capacity_mut().unwrap().replace_text("1");
    let stale_capacity = editor.capacity().content_revision();
    editor.capacity_mut().unwrap().replace_text("2");
    assert_eq!(editor.capacity_limit(stale_capacity), None);
    assert_eq!(
        editor.capacity_limit(editor.capacity().content_revision()),
        Some(2)
    );
    editor.toggle_maintenance();
    assert_eq!(
        editor.capacity_limit(editor.capacity().content_revision()),
        None
    );
    let old_picker = editor.begin_file(false).unwrap();
    assert!(editor.begin_file(true).is_none());
    editor.select(Some(first));
    let current_picker = editor.begin_file(true).unwrap();
    assert!(
        editor
            .finish_file(old_picker, Ok(Some("old.json".into())))
            .is_none()
    );
    assert!(editor.file_picker_pending());
    assert!(matches!(
        editor.finish_file(current_picker, Ok(Some("current.json".into()))),
        Some(editor::MemoryFileIntent::Export(_))
    ));
    assert!(
        editor
            .finish_file(current_picker, Ok(Some("duplicate.json".into())))
            .is_none()
    );
    editor.select(Some(first));
    editor.request_delete();
    let confirmation = editor.epoch();
    assert!(
        matches!(editor.command(Operation::Delete, editor.draft().unwrap().content().content_revision()), Some(MemoryCommand::SoftDelete { id }) if id == first)
    );
    editor.select(Some(second));
    editor.select(Some(first));
    assert_ne!(confirmation, editor.epoch());
    assert!(
        editor
            .command(
                Operation::Delete,
                editor.draft().unwrap().content().content_revision()
            )
            .is_none()
    );
    editor.content_mut().unwrap().replace_text("new content");
    let stale = editor.draft().unwrap().content().content_revision();
    editor.content_mut().unwrap().replace_text("other");
    editor.content_mut().unwrap().replace_text("new content");
    assert!(editor.command(Operation::Save, stale).is_none());
    editor.discard(stale);
    assert!(editor.dirty());
    assert!(
        matches!(editor.command(Operation::Save, editor.draft().unwrap().content().content_revision()), Some(MemoryCommand::Update { id, content, .. }) if id == first && content == "new content")
    );
    editor.select(Some(second));
    assert_eq!(editor.draft().unwrap().id(), Some(first));
    editor.discard(editor.draft().unwrap().content().content_revision());
    editor.select(Some(second));
    let second_epoch = editor.epoch();
    editor.select(Some(second));
    assert_ne!(second_epoch, editor.epoch());

    let snapshot = presenter
        .edit_memories(
            character,
            snapshot,
            vec![MemoryCommand::Forget { id: first }],
        )
        .await
        .unwrap()
        .snapshot;
    let page = MemoryListPage::from_snapshot(snapshot, MemoryListQuery::default()).unwrap();
    let refresh = Uuid::new_v4();
    editor.record_request(refresh, MemoryReceiptKind::Page, Ok(()));
    assert_eq!(
        editor.finish_request(refresh, character, Ok(MemoryReceipt::Page(Box::new(page)))),
        MemoryObservation::Page
    );
    editor.select(Some(first));
    assert_eq!(editor.record().unwrap().state, MemoryState::Forgotten);
    assert!(editor.content_mut().is_none());
    editor.recall_query_mut().unwrap().replace_text("first");
    let stale = editor.draft().unwrap().recall_query().content_revision();
    editor.recall_query_mut().unwrap().replace_text("different");
    editor.recall_query_mut().unwrap().replace_text("first");
    assert!(editor.recall_intent(stale).is_none());
    assert_eq!(
        editor
            .recall_intent(editor.draft().unwrap().recall_query().content_revision())
            .unwrap()
            .0,
        first
    );
    let recall = Uuid::new_v4();
    editor.record_recall(recall, Ok(()));
    assert!(editor.recall_query_mut().is_none());
    editor.select(Some(second));
    editor.select(Some(first));
    assert!(!editor.finish_recall(recall, Ok(Some("late".into()))));
    assert!(editor.draft().unwrap().recall_result().is_none());
    app.shutdown().await.unwrap();
}
