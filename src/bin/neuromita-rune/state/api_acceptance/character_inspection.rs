use super::*;

#[test]
fn character_inspector_reads_filters_exports_and_previews_scoped_data() {
    let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
    use neuromita::timeline::storage::assets::TimelineAssetStore;
    use neuromita::{
        api::{ChatApi, VariableTransferApi},
        character::CharacterId,
        presentation::character_inspector::InspectorKind,
        timeline::domain::TimelineMessagePart,
    };
    let profile =
        Profile(std::env::temp_dir().join(format!("rune-inspector-{}", uuid::Uuid::new_v4())));
    std::fs::create_dir(&profile.0).unwrap();
    let (mut rt, rx) = open(&profile);
    let mut screenshots = Screenshots::new();
    wait_for(&mut rt, &rx, |s| {
        s.selection.is_some() && s.characters_ui.profile().ready()
    });
    let active = rt.state.selection.unwrap();
    let vars = std::collections::BTreeMap::from([
        ("alpha", serde_json::json!("fixture text")),
        ("beta", serde_json::json!(7)),
        ("gamma", serde_json::json!("another text")),
    ]);
    let format = "neuromita-user-character-variables";
    let scope = "user_variables_only";
    let bytes = serde_json::to_vec(&(format, 1u32, scope, CharacterId::Kind, &vars)).unwrap();
    let checksum = ring::digest::digest(&ring::digest::SHA256, &bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let archive=serde_json::to_vec(&serde_json::json!({"format":format,"version":1,"scope":scope,"source_character":CharacterId::Kind,"variables":vars,"checksum_sha256":checksum})).unwrap();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let preview = VariableTransferApi::preview_import(CharacterId::Kind, &archive)
                .await
                .unwrap();
            VariableTransferApi::apply_confirmed(
                CharacterId::Kind,
                preview,
                true,
                &tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap();
        });
    let store = TimelineAssetStore::new(profile.0.join("TimelineAssets"), 8 * 1024 * 1024).unwrap();
    let bytes = include_bytes!("../../../../../assets/avatars/kind.png");
    let asset = store.import("image/png", bytes.as_slice()).unwrap();
    let message = neuromita::timeline::file_attachments::compose_local_file_message(
        CharacterId::Kind,
        String::new(),
        TimelineMessagePart::Image {
            asset: asset.clone(),
        },
    )
    .unwrap();
    let event = ChatApi::publish_conversation_message(message).unwrap();
    let other = neuromita::timeline::file_attachments::compose_local_file_message(
        CharacterId::Crazy,
        String::new(),
        TimelineMessagePart::Image { asset },
    )
    .unwrap();
    ChatApi::publish_conversation_message(other).unwrap();
    fn scroll(rt: &mut Runtime<State>, key: &str) {
        let key = key.to_owned();
        rt.update_if(move |_, tx| {
            tx.scroll_into_view(&key);
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
    }
    fn click(rt: &mut Runtime<State>, key: &str) {
        scroll(rt, key);
        tap(rt, key);
    }
    fn ready(rt: &mut Runtime<State>, rx: &mpsc::Receiver<Update>) {
        wait_for(rt, rx, |s| {
            s.characters_ui.data.inspector().is_some_and(|i| i.ready())
        });
        assert!(
            rt.state
                .characters_ui
                .data
                .inspector()
                .unwrap()
                .error()
                .is_none(),
            "{:?}",
            rt.state.characters_ui.data.inspector().unwrap().error()
        );
    }
    tap(&mut rt, "settings-tab-characters");
    tap(&mut rt, "characters-select-Kind");
    click(&mut rt, "settings-section-characters-history");
    click(&mut rt, "characters-data-open");
    ready(&mut rt, &rx);
    let snapshot = rt
        .state
        .characters_ui
        .data
        .inspector()
        .unwrap()
        .snapshot()
        .unwrap();
    assert_eq!(snapshot.rows(InspectorKind::Variables).len(), 3);
    assert_eq!(snapshot.rows(InspectorKind::Images).len(), 1);
    assert_eq!(
        snapshot.rows(InspectorKind::Images)[0].image.unwrap().event,
        event
    );
    click(&mut rt, "inspector-extended");
    rt.update(|_, tx| tx.focus("inspector-row-0", true));
    rt.frame(0.016);
    rt.settle_all();
    rt.frame(0.016);
    rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: Default::default(),
    });
    rt.frame(0.016);
    rt.settle_all();
    rt.frame(0.016);
    assert!(rt.find("inspector-copy").is_some());
    screenshots.capture(&mut rt, "character-inspector-variables");
    click(&mut rt, "inspector-search");
    rt.paste("fixture".to_owned());
    rt.frame(0.016);
    rt.settle_all();
    rt.frame(0.016);
    assert_eq!(
        rt.state
            .characters_ui
            .data
            .inspector()
            .unwrap()
            .match_count(),
        1
    );
    click(&mut rt, "inspector-export");
    let file = profile.0.join("filtered.json");
    rt.resolve_file_dialog(Some(file.clone())).unwrap();
    rt.frame(0.016);
    rt.settle_all();
    rt.frame(0.016);
    ready(&mut rt, &rx);
    let report: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(report["rows"].as_array().unwrap().len(), 1);
    assert_eq!(report["rows"][0]["name"], "alpha");
    click(&mut rt, "inspector-tab-images");
    click(&mut rt, "inspector-row-0");
    ready(&mut rt, &rx);
    for _ in 0..100 {
        if rt
            .state
            .characters_ui
            .data
            .inspector()
            .unwrap()
            .preview_ready()
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
        rt.frame(0.016);
    }
    assert!(
        rt.state
            .characters_ui
            .data
            .inspector()
            .unwrap()
            .preview_ready()
    );
    assert_eq!(
        rt.state
            .characters_ui
            .data
            .inspector()
            .unwrap()
            .preview_size()
            .unwrap()[1],
        160
    );
    rt.set_viewport((1440.0, 900.0), 1.25);
    rt.frame(0.016);
    rt.frame(0.016);
    ready(&mut rt, &rx);
    for _ in 0..100 {
        if rt
            .state
            .characters_ui
            .data
            .inspector()
            .unwrap()
            .preview_size()
            .is_some_and(|size| size[1] == 200)
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
        rt.frame(0.016);
    }
    assert_eq!(
        rt.state
            .characters_ui
            .data
            .inspector()
            .unwrap()
            .preview_size()
            .unwrap()[1],
        200
    );
    rt.set_viewport((1440.0, 900.0), 1.0);
    rt.frame(0.016);
    rt.frame(0.016);
    ready(&mut rt, &rx);
    screenshots.capture(&mut rt, "character-inspector-images");
    click(&mut rt, "inspector-caption");
    rt.paste("Синий рисунок".to_owned());
    rt.frame(0.016);
    rt.settle_all();
    rt.frame(0.016);
    click(&mut rt, "inspector-caption-save");
    ready(&mut rt, &rx);
    let row = &rt
        .state
        .characters_ui
        .data
        .inspector()
        .unwrap()
        .snapshot()
        .unwrap()
        .rows(InspectorKind::Images)[0];
    assert_eq!(row.record["image_description"], "Синий рисунок");
    assert_eq!(row.image.unwrap().event, event);
    click(&mut rt, "inspector-row-0");
    ready(&mut rt, &rx);
    click(&mut rt, "inspector-caption-reset");
    ready(&mut rt, &rx);
    let row = &rt
        .state
        .characters_ui
        .data
        .inspector()
        .unwrap()
        .snapshot()
        .unwrap()
        .rows(InspectorKind::Images)[0];
    assert!(row.record.get("image_description").is_none());
    click(&mut rt, "inspector-tab-embeddings");
    screenshots.capture(&mut rt, "character-inspector-embeddings");
    use neuromita::timeline::{
        domain::{BranchId, SessionId, TimelineRepository},
        storage::SqliteTimelineRepository,
    };
    let alternate = BranchId::new();
    let mut external = SqliteTimelineRepository::open(profile.0.join("timeline.sqlite3")).unwrap();
    external
        .create_session(SessionId::new(), alternate)
        .unwrap();
    use neuromita::{
        memory::{MemoryChange, MemoryId, MemoryPriority, MemoryRecord},
        timeline::domain::{EventDraft, EventKind},
    };
    let branch = rt
        .state
        .characters_ui
        .data
        .inspector()
        .unwrap()
        .snapshot()
        .unwrap()
        .fence
        .selection
        .branch_id;
    let mut checkpoint = EventDraft::new(EventKind::Checkpoint);
    checkpoint.payload.insert(
        "snapshot".into(),
        serde_json::json!({"scene":"private fixture"}),
    );
    let mut memory = EventDraft::new(EventKind::CharacterMemoryChanged);
    memory.actor = Some(CharacterId::Kind.to_string());
    memory.observers.insert(CharacterId::Kind);
    memory.payload.insert(
        "change".into(),
        serde_json::json!(MemoryChange::Upsert(MemoryRecord::fact(
            MemoryId::new(),
            MemoryPriority::High,
            "private fixture"
        ))),
    );
    let mut state = EventDraft::new(EventKind::CharacterStateChanged);
    state.actor = memory.actor.clone();
    state.observers.insert(CharacterId::Kind);
    state.payload.insert(
        "state".into(),
        serde_json::json!({"attitude":84.0,"boredom":10.0,"stress":5.0}),
    );
    let head = external.branch(branch).unwrap().head_sequence;
    external
        .append(
            branch,
            head,
            "inspector:details",
            serde_json::json!({}),
            vec![checkpoint, memory, state],
        )
        .unwrap();
    click(&mut rt, "inspector-tab-events");
    ready(&mut rt, &rx);
    let audit = rt
        .state
        .characters_ui
        .data
        .inspector()
        .unwrap()
        .snapshot()
        .unwrap();
    assert!(
        audit
            .rows(InspectorKind::Events)
            .iter()
            .any(|row| row.record["event"] == serde_json::json!(event))
    );
    assert!(audit.rows(InspectorKind::Images).is_empty());
    assert!(!audit.can_edit_captions);

    let catalog = audit.event_catalog.as_ref().unwrap();
    let position = catalog
        .sources
        .iter()
        .position(|s| s.target.branch == alternate)
        .unwrap();
    let original = catalog.selected.target;
    let events = audit.rows(InspectorKind::Events);
    let marker = events
        .iter()
        .position(|row| row.record["scope"] == "branch")
        .unwrap();
    assert_eq!(events[marker + 1].record["change"]["operation"], "upsert");
    assert_eq!(
        events[marker + 2].record["change"]["state_after"]["attitude"],
        84.0
    );
    let bytes = audit
        .export(InspectorKind::Events, &Default::default())
        .unwrap();
    assert!(
        !String::from_utf8(bytes)
            .unwrap()
            .contains("private fixture")
    );
    for offset in 0..3 {
        click(&mut rt, &format!("inspector-row-{}", marker + offset));
        assert!(rt.find("inspector-detail-heading").is_some());
    }
    screenshots.capture_at(
        &mut rt,
        "character-inspector-events",
        Some(&format!("inspector-row-{}", marker + 2)),
    );
    click(&mut rt, "inspector-source-value");
    screenshots.capture(&mut rt, "character-inspector-sources");
    tap(&mut rt, &format!("inspector-source-option-{position}"));
    ready(&mut rt, &rx);
    let other = rt
        .state
        .characters_ui
        .data
        .inspector()
        .unwrap()
        .snapshot()
        .unwrap();
    assert_eq!(
        other.event_catalog.as_ref().unwrap().selected.target.branch,
        alternate
    );
    assert!(other.rows(InspectorKind::Events).is_empty());
    assert_eq!(other.fence.at.branch_id, original.branch.0);
    let export: serde_json::Value = serde_json::from_slice(
        &other
            .export(InspectorKind::Events, &Default::default())
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        export["anchor"]["branch_id"],
        serde_json::json!(alternate.0)
    );
    assert_eq!(
        export["inspection_target"]["branch"],
        serde_json::json!(alternate.0)
    );
    assert_eq!(rt.state.selection.unwrap(), active);

    click(&mut rt, "inspector-tab-history");
    wait_for(&mut rt, &rx, |s| {
        s.characters_ui
            .data
            .history()
            .is_some_and(|h| h.pending().is_none())
    });
    assert!(rt.state.characters_ui.data.inspector().is_none());
    click(&mut rt, "inspector-tab-variables");
    ready(&mut rt, &rx);
    assert_eq!(rt.state.selection, Some(active));
    click(&mut rt, "inspector-close");
    assert!(rt.state.characters_ui.data.inspector().is_none());
    assert!(!rt.state.inspector_result(
        uuid::Uuid::new_v4(),
        CharacterId::Kind,
        Err("stale".into())
    ));
}
