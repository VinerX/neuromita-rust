//! Runtime and projection regressions for the Sandbox ownership boundary.
use super::*;
use crate::desktop::features::chat::{ConversationUi, RequestPhase};
use neuromita::{
    character::{CharacterId, CharacterState},
    presentation::{ChatModel, RequestView},
    request::{
        DatasetCapture, DurableRequestResolution, ProcessingStage, RequestId, RequestMetadata,
        RequestSnapshot, RequestSource, RequestState, ToolActivity, TurnIntent,
    },
    timeline::{
        ContextAnchor, EventId,
        domain::{BranchId, EventKind, MessageRole, ProjectedMessage},
        selection::TimelineSelection,
    },
};
use rune::{Env, Runtime};

fn request(
    id: u128,
    character: CharacterId,
    intent: TurnIntent,
    state: RequestState,
) -> RequestView {
    let metadata = RequestMetadata {
        id: RequestId(uuid::Uuid::from_u128(id)),
        character_id: character,
        source: RequestSource::Presenter,
        intent,
    };
    RequestView {
        metadata: metadata.clone(),
        observation_error: None,
        snapshot: Arc::new(RequestSnapshot {
            metadata,
            streamed_json: None,
            streamed_text: None,
            tool_activity: None,
            retrieval_stage: None,
            revision: 1,
            state,
            dataset: DatasetCapture::default(),
            cancel_reason: None,
            durable_resolution: None,
        }),
    }
}

pub(super) fn snapshot(
    revision: u64,
    head: u64,
    requests: Vec<RequestView>,
    messages: Vec<ProjectedMessage>,
) -> Box<ConversationSnapshot> {
    Box::new(ConversationSnapshot {
        group: None,
        read_only: false,
        hardcore: false,
        character: CharacterId::Crazy,
        at: ContextAnchor {
            branch_id: uuid::Uuid::nil(),
            through: head,
        },
        selection: TimelineSelection {
            branch_id: BranchId(uuid::Uuid::nil()),
            generation: 1,
        },
        state: CharacterState {
            accepted_replies: 0,
            revision: 0,
            attitude: 0.0,
            boredom: 0.0,
            stress: 0.0,
        },
        actionable_messages: Arc::new(messages.iter().map(|m| m.event_id).collect()),
        messages: Arc::new(messages.into_iter().map(Arc::new).collect()),
        participants: Default::default(),
        accepted_replies: Default::default(),
        latest_usage: None,
        requests: Arc::new(ChatModel {
            closed: false,
            revision,
            requests,
            discovery_error: None,
        }),
        settings: crate::desktop::settings_state::fixture(),
        preset: Default::default(),
        preset_name: Some("fixture".into()),
        model: Ok("model".into()),
        preset_setup_required: false,
    })
}

fn request_tick(
    previous: &ConversationSnapshot,
    revision: u64,
    requests: Vec<RequestView>,
) -> Box<ConversationSnapshot> {
    Box::new(ConversationSnapshot {
        group: None,
        read_only: previous.read_only,
        hardcore: previous.hardcore,
        character: previous.character,
        at: previous.at,
        selection: previous.selection,
        state: previous.state.clone(),
        messages: Arc::clone(&previous.messages),
        actionable_messages: Arc::clone(&previous.actionable_messages),
        participants: Arc::clone(&previous.participants),
        accepted_replies: Arc::clone(&previous.accepted_replies),
        latest_usage: previous.latest_usage.clone(),
        requests: Arc::new(ChatModel {
            closed: false,
            revision,
            requests,
            discovery_error: None,
        }),
        settings: Arc::clone(&previous.settings),
        preset: previous.preset,
        preset_name: previous.preset_name.clone(),
        model: Ok("model".into()),
        preset_setup_required: previous.preset_setup_required,
    })
}

fn message(id: u128, role: MessageRole) -> ProjectedMessage {
    ProjectedMessage {
        event_id: EventId(uuid::Uuid::from_u128(id)),
        request_id: None,
        diagnostic_request_id: None,
        kind: EventKind::PlayerMessage,
        message_id: id.to_string(),
        external_message_id: None,
        sequence: id as u64,
        learned_at: 0,
        occurred_at_unix_ms: 0,
        role,
        speaker: Some("player".into()),
        content: "fixture".into(),
        fields: Default::default(),
    }
}

fn text(rt: &Runtime<State>, key: &str) -> Option<String> {
    rt.elements()
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key))
        .and_then(|e| e.text)
}

fn pending_text_key(id: RequestId) -> String {
    format!("game-pending-text-{}", id.0)
}

fn frame(rt: &mut Runtime<State>) {
    for _ in 0..4 {
        rt.frame(0.016);
    }
}

#[path = "sandbox_reactivity/history_inspection.rs"]
mod history_inspection;
#[path = "sandbox_reactivity/personal.rs"]
mod personal;
#[path = "sandbox_reactivity/slot5301.rs"]
mod slot5301;
#[path = "sandbox_reactivity/unity_preview.rs"]
mod unity_preview;

#[test]
fn sandbox_read_only_request_context_follows_the_visible_assistant_reply() {
    let (mut state, mut commands) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    state.settings = Some(crate::desktop::settings_state::fixture());
    state.selection = Some(ChatSelection {
        character: CharacterId::Crazy,
        revision: 1,
    });
    state.navigate(Page::Sandbox);
    let origin = state.origin().unwrap();

    let mut previous = message(1, MessageRole::Assistant);
    previous.request_id = Some(RequestId(uuid::Uuid::from_u128(10)));
    let expected = RequestId(uuid::Uuid::from_u128(20));
    let mut reply = message(2, MessageRole::Assistant);
    reply.kind = EventKind::CharacterMessage;
    reply.speaker = Some(CharacterId::Kind.to_string());
    reply.request_id = Some(RequestId(uuid::Uuid::from_u128(21)));
    reply.diagnostic_request_id = Some(expected);
    let mut next = snapshot(
        1,
        3,
        vec![],
        vec![previous, reply, message(3, MessageRole::User)],
    );
    next.read_only = true;
    assert!(state.observe_conversation(origin, next).is_some());
    assert!(!state.sandbox_live());
    while commands.try_recv().is_ok() {}

    state.sandbox_diagnostics();

    let Command::DiagnosticView(actual_origin, ticket, Some(id)) = commands.try_recv().unwrap()
    else {
        panic!("expected a scoped reply")
    };
    assert!(
        actual_origin == origin
            && id.request == expected
            && id.author == CharacterId::Kind
            && id.live_selection.is_some()
    );
    assert!(state.sandbox_ui.diagnostics.open);
    let mut cleared = snapshot(2, 4, vec![], vec![]);
    cleared.read_only = true;
    state.observe_conversation(origin, cleared).unwrap();
    assert!(!state.sandbox_ui.diagnostics.open);
    assert!(!state.apply(Update::DiagnosticView(origin, ticket, None)));
}

#[test]
fn sandbox_shows_last_reply_context_tokens_without_opening_debug() {
    let (mut state, _commands) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    state.selection = Some(neuromita::presentation::ChatSelection {
        character: CharacterId::Crazy,
        revision: 1,
    });
    state.navigate(Page::Sandbox);
    let origin = state.origin().unwrap();
    let mut next = snapshot(1, 1, vec![], vec![message(1, MessageRole::Assistant)]);
    let usage = neuromita::request::UsageTrace {
        actual: Some(neuromita::request::ActualUsage {
            input_tokens: Some(1234),
            output_tokens: Some(56),
            total_tokens: Some(1290),
            cached_input_tokens: Some(700),
        }),
        ..Default::default()
    };
    next.latest_usage = Some(usage);
    assert!(state.observe_conversation(origin, next).is_some());
    let mut rt = Runtime::new(
        state,
        crate::desktop::view,
        (1440.0, 900.0),
        Env::new(true, 1.0),
    );
    frame(&mut rt);
    let value = text(&rt, "sandbox-token-usage").expect("visible token strip");
    for count in ["1234", "56", "1290", "700"] {
        assert!(value.contains(count), "{value}");
    }
    assert!(!value.contains('~'));
}

#[test]
fn sandbox_empty_preset_catalog_blocks_send_until_available_and_offers_settings() {
    let (mut state, mut commands) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    state.settings = Some(crate::desktop::settings_state::fixture());
    state.selection = Some(ChatSelection {
        character: CharacterId::Crazy,
        revision: 1,
    });
    state.navigate(Page::Sandbox);
    let origin = state.origin().unwrap();
    let mut rt = Runtime::new(
        state,
        crate::desktop::view,
        (1440.0, 900.0),
        Env::new(true, 1.0),
    );
    let publish = |rt: &mut Runtime<State>, rev, blocked| {
        let mut next = snapshot(rev, 0, vec![], vec![]);
        next.preset_setup_required = blocked;
        if blocked {
            next.model = Err(neuromita::generation::PresetCatalogError::NotFound(
                neuromita::generation::PresetId(0),
            ));
        }
        rt.update_if(|s, tx| s.apply_rendered(Update::Snapshot(origin, next), tx));
        rt.settle_all();
        frame(rt);
    };
    publish(&mut rt, 1, true);
    assert!(rt.find("sandbox-preset-setup").is_some());
    rt.state
        .chat
        .composer_mut()
        .editor_mut()
        .replace_text("pending draft");
    while commands.try_recv().is_ok() {}
    assert!(rt.state.submit_binding().is_none());
    rt.state.submit_current();
    assert!(commands.try_recv().is_err());
    publish(&mut rt, 2, false);
    assert!(rt.find("sandbox-preset-setup").is_none());
    assert!(
        rt.state.submit_binding().is_some(),
        "configured preset restores send"
    );
    publish(&mut rt, 3, true);
    assert_eq!(rt.state.chat.composer().editor().text, "pending draft");
    let (x, y) = rt.find("sandbox-open-preset-settings").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    frame(&mut rt);
    assert_eq!(rt.state.page, Page::Settings);
    assert_eq!(
        rt.state.settings_ui.tab,
        crate::desktop::settings_state::Tab::Section(neuromita::settings::SettingsArea::Api)
    );
}

#[test]
fn rune_reactivity_sandbox_request_projection_ignores_nonvisual_observations() {
    let mut state = State::fixture();
    state.preview = false;
    state.connection = Connection::Connected("fixture".into());
    state.settings = Some(crate::desktop::settings_state::fixture());
    let selection = ChatSelection {
        character: CharacterId::Crazy,
        revision: 1,
    };
    state.selection = Some(selection);
    state.navigate(Page::Sandbox);
    let origin = state.origin().unwrap();
    let mut rt = Runtime::new(
        state,
        crate::desktop::view,
        (1440.0, 900.0),
        Env::new(true, 1.0),
    );
    rt.add_font(include_bytes!("../../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice());
    let mut current = request(
        1,
        selection.character,
        TurnIntent::Initiate,
        RequestState::Processing(ProcessingStage::GeneratingText),
    );
    let mut unrelated = request(
        2,
        CharacterId::Kind,
        TurnIntent::Initiate,
        RequestState::Pending,
    );
    let publish =
        |rt: &mut Runtime<State>, revision, current: &RequestView, unrelated: &RequestView| {
            let next = snapshot(
                revision,
                0,
                vec![current.clone(), unrelated.clone()],
                vec![],
            );
            rt.update_if(|s, tx| s.apply_rendered(Update::Snapshot(origin, next), tx));
            frame(rt);
        };
    publish(&mut rt, 1, &current, &unrelated);
    rt.settle_all();
    frame(&mut rt);
    let baseline = rt.stats.rebuilds;
    let version = rt.state.chat.conversation().history().version(true);
    for revision in 2..6 {
        let r = Arc::make_mut(&mut current.snapshot);
        r.revision = revision;
        r.streamed_json = Some(format!("raw provider JSON {revision}").into());
        Arc::make_mut(&mut unrelated.snapshot).revision = revision;
        publish(&mut rt, revision, &current, &unrelated);
        assert_eq!(rt.stats.rebuilds, baseline, "nonvisual update rebuilt root");
        assert_eq!(
            rt.state.chat.conversation().history().version(true),
            version,
            "empty history churned its generation"
        );
        assert_eq!(
            rt.state
                .chat
                .conversation()
                .snapshot()
                .unwrap()
                .requests
                .revision,
            revision
        );
    }
    let r = Arc::make_mut(&mut current.snapshot);
    r.revision = 6;
    r.tool_activity = Some(ToolActivity {
        name: "search".into(),
        args: "first".into(),
        json: "{}".into(),
        executing: false,
    });
    publish(&mut rt, 6, &current, &unrelated);
    rt.settle_all();
    frame(&mut rt);
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref().is_some_and(|t| t.contains("search")))
    );
    let baseline = rt.stats.rebuilds;
    for revision in 7..10 {
        let r = Arc::make_mut(&mut current.snapshot);
        r.revision = revision;
        let tool = r.tool_activity.as_mut().unwrap();
        tool.args = format!("arg {revision}").into();
        tool.json = format!("json {revision}").into();
        publish(&mut rt, revision, &current, &unrelated);
        assert_eq!(
            rt.stats.rebuilds, baseline,
            "invisible tool arguments rebuilt root"
        );
    }
    let r = Arc::make_mut(&mut current.snapshot);
    r.revision = 10;
    r.streamed_text = Some("Visible response".into());
    r.tool_activity.as_mut().unwrap().executing = true;
    publish(&mut rt, 10, &current, &unrelated);
    assert_eq!(
        text(&rt, "sandbox-streamed-label").as_deref(),
        Some("Visible response")
    );
    assert!(
        rt.stats.rebuilds > baseline,
        "visible response did not invalidate"
    );
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some("sandbox-streamed-label") && e.revealing)
    );
    assert!(
        rt.state
            .chat
            .conversation()
            .active_request()
            .unwrap()
            .snapshot
            .can_cancel()
    );
    let r = Arc::make_mut(&mut current.snapshot);
    r.revision = 11;
    r.state = RequestState::Processing(ProcessingStage::Accepting {
        text: "Visible response".into(),
    });
    publish(&mut rt, 11, &current, &unrelated);
    assert!(
        !rt.state
            .chat
            .conversation()
            .active_request()
            .unwrap()
            .snapshot
            .can_cancel()
    );
    assert!(
        rt.state.chat.conversation().request_visual().unwrap().phase == RequestPhase::Accepting
    );
    let r = Arc::make_mut(&mut current.snapshot);
    r.revision = 12;
    r.durable_resolution = Some(DurableRequestResolution::AcceptedElsewhere(EventId::new()));
    publish(&mut rt, 12, &current, &unrelated);
    rt.settle_all();
    frame(&mut rt);
    assert!(rt.state.chat.conversation().active_request().is_none());
    assert!(rt.find("sandbox-streamed-label").is_none());
    println!(
        "sandbox request projection: 4 raw provider + unrelated ticks, 3 tool argument ticks: 0 root rebuilds; visible reveal, accepting, durable resolution verified"
    );
}

#[test]
fn rune_reactivity_sandbox_hidden_observations_keep_latest_state_without_root_rebuilds() {
    let mut state = State::fixture();
    state.preview = false;
    state.connection = Connection::Connected("fixture".into());
    state.settings = Some(crate::desktop::settings_state::fixture());
    let selection = ChatSelection {
        character: CharacterId::Crazy,
        revision: 4,
    };
    state.selection = Some(selection);
    let origin = state.origin().unwrap();
    let mut rt = Runtime::new(
        state,
        crate::desktop::view,
        (1440.0, 900.0),
        Env::new(true, 1.0),
    );
    rt.add_font(include_bytes!("../../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice());
    rt.settle_all();
    frame(&mut rt);
    let baseline = rt.stats.rebuilds;
    let mut current = request(
        1,
        selection.character,
        TurnIntent::Initiate,
        RequestState::Processing(ProcessingStage::GeneratingText),
    );
    for revision in 1..=4 {
        let r = Arc::make_mut(&mut current.snapshot);
        r.revision = revision;
        r.streamed_text = Some(format!("chunk {revision}").into());
        let next = snapshot(revision, 0, vec![current.clone()], vec![]);
        rt.update_if(|s, tx| s.apply_rendered(Update::Snapshot(origin, next), tx));
        rt.update_if(|s, tx| {
            s.apply_rendered(
                Update::SpeechDraft(SpeechDraftSnapshot {
                    selection,
                    revision,
                    draft: format!("draft {revision}"),
                }),
                tx,
            )
        });
        frame(&mut rt);
        assert_eq!(rt.stats.rebuilds, baseline);
        assert_eq!(
            rt.state
                .chat
                .conversation()
                .snapshot()
                .unwrap()
                .requests
                .revision,
            revision
        );
        assert_eq!(
            rt.state.chat.composer().editor().text,
            format!("draft {revision}")
        );
    }
    let foreign = ChatOrigin {
        selection_revision: origin.selection_revision - 1,
        ..origin
    };
    let stale = snapshot(99, 0, vec![], vec![]);
    rt.update_if(|s, tx| s.apply_rendered(Update::Snapshot(foreign, stale), tx));
    frame(&mut rt);
    assert_eq!(
        rt.state
            .chat
            .conversation()
            .snapshot()
            .unwrap()
            .requests
            .revision,
        4
    );
    assert_eq!(rt.stats.rebuilds, baseline);
    rt.update_if(|s, _| {
        s.navigate(Page::Sandbox);
        true
    });
    rt.settle_all();
    frame(&mut rt);
    assert_eq!(
        text(&rt, "sandbox-streamed-label").as_deref(),
        Some("chunk 4")
    );
    assert_eq!(rt.state.chat.composer().editor().text, "draft 4");
    assert_eq!(
        rt.state.chat.conversation().streaming_content().unwrap().1,
        "chunk 4"
    );
    println!(
        "hidden Sandbox: 4 conversation + 4 draft observations + stale origin: 0 root rebuilds; latest state visible on navigation"
    );
}

#[test]
fn rune_reactivity_sandbox_projection_reindexes_after_prune_and_acceptance() {
    let mut owner = ConversationUi::default();
    let user = message(10, MessageRole::User);
    let mut group_input = message(11, MessageRole::User);
    group_input.fields.insert(
        "participants".into(),
        serde_json::json!(["player", "crazy", "kind"]),
    );
    let unrelated = request(
        3,
        CharacterId::Kind,
        TurnIntent::Initiate,
        RequestState::Pending,
    );
    let mut selected = request(
        1,
        CharacterId::Crazy,
        TurnIntent::Reply(user.event_id),
        RequestState::Processing(ProcessingStage::GeneratingText),
    );
    Arc::make_mut(&mut selected.snapshot).streamed_text = Some("provisional".into());
    let group_reply = request(
        2,
        CharacterId::Crazy,
        TurnIntent::Reply(group_input.event_id),
        RequestState::Pending,
    );
    let obs = owner.observe(snapshot(
        1,
        11,
        vec![unrelated.clone(), selected.clone(), group_reply.clone()],
        vec![user.clone(), group_input.clone()],
    ));
    assert!(obs.changed && obs.reset);
    assert_eq!(
        owner.active_request().unwrap().metadata.id,
        selected.metadata.id
    );
    assert_eq!(owner.streaming_content().unwrap().1, "provisional");
    let obs = owner.observe(snapshot(
        2,
        11,
        vec![selected.clone(), group_reply.clone()],
        vec![user.clone(), group_input.clone()],
    ));
    assert!(!obs.changed, "pruning unrelated request invalidated view");
    assert_eq!(
        owner.active_request().unwrap().metadata.id,
        selected.metadata.id
    );
    let mut accepted = message(12, MessageRole::Assistant);
    accepted.request_id = Some(selected.metadata.id);
    let obs = owner.observe(snapshot(
        3,
        12,
        vec![selected.clone(), group_reply.clone()],
        vec![user.clone(), group_input.clone(), accepted],
    ));
    assert!(obs.changed && obs.timeline_changed);
    assert!(
        owner.streaming_content().is_none(),
        "accepted Timeline response still rendered as provisional"
    );
    let obs = owner.observe(snapshot(
        4,
        13,
        vec![selected.clone(), group_reply],
        vec![user.clone()],
    ));
    assert!(obs.changed);
    Arc::make_mut(&mut selected.snapshot).state = RequestState::Cancelled;
    let obs = owner.observe(snapshot(5, 13, vec![selected.clone()], vec![user.clone()]));
    assert!(obs.changed);
    assert!(owner.active_request().is_none());
    let visual = owner.request_visual().unwrap();
    assert!(visual.phase == RequestPhase::Stopped && visual.retry);
    let obs = owner.observe(snapshot(
        6,
        14,
        vec![selected],
        vec![user, message(14, MessageRole::User)],
    ));
    assert!(obs.changed);
    assert!(
        owner.request_visual().is_none(),
        "obsolete failed turn should not occupy the current tail"
    );
}

#[test]
fn rune_reactivity_camera_settings_observe_hidden_conversation_and_send_gate() {
    use super::super::settings_state::Tab;
    use crate::desktop_common::contracts::capture::View;
    use neuromita::settings::SettingsArea;
    let (mut state, mut commands) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    state.settings = Some(crate::desktop::settings_state::fixture());
    state.selection = Some(ChatSelection {
        character: CharacterId::Crazy,
        revision: 1,
    });
    state.chat.selection_changed();
    state.observe_capture(View {
        available: true,
        cameras: vec![],
        camera_ids: vec![],
        camera_inventory: uuid::Uuid::new_v4(),
        busy: false,
        frames: Arc::from([]),
        preview_id: None,
        preview_origin: None,
        status: String::new(),
    });
    state.navigate(Page::Settings);
    state.select_settings_tab(Tab::Section(SettingsArea::Images));
    let origin = state.origin().unwrap();
    let mut rt = Runtime::new(
        state,
        crate::desktop::view,
        (1440.0, 900.0),
        Env::new(true, 1.0),
    );
    rt.add_font(include_bytes!("../../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice());
    rt.settle_all();
    frame(&mut rt);
    let enabled = |rt: &Runtime<State>| {
        rt.elements()
            .iter()
            .find(|e| !e.exiting && e.key.as_deref() == Some("images-refresh-cameras"))
            .expect("refresh camera button")
            .focusable
    };
    assert!(!rt.state.camera_controls_ready());
    assert!(!enabled(&rt));
    let baseline = rt.stats.rebuilds;
    let stale = ChatOrigin {
        selection_revision: 0,
        ..origin
    };
    rt.update_if(|s, tx| {
        s.apply_rendered(Update::Snapshot(stale, snapshot(1, 0, vec![], vec![])), tx)
    });
    frame(&mut rt);
    assert_eq!(rt.stats.rebuilds, baseline);
    assert!(!enabled(&rt));
    rt.update_if(|s, tx| {
        s.apply_rendered(Update::Snapshot(origin, snapshot(1, 0, vec![], vec![])), tx)
    });
    frame(&mut rt);
    assert!(rt.state.camera_controls_ready());
    assert!(enabled(&rt));
    assert!(rt.stats.rebuilds > baseline);
    let baseline = rt.stats.rebuilds;
    rt.update_if(|s, tx| {
        s.apply_rendered(Update::Snapshot(origin, snapshot(2, 0, vec![], vec![])), tx)
    });
    frame(&mut rt);
    assert_eq!(rt.stats.rebuilds, baseline);
    rt.update_if(|s, _| {
        s.navigate(Page::Sandbox);
        s.chat
            .composer_mut()
            .editor_mut()
            .replace_text("pending send");
        s.submit_message();
        s.navigate(Page::Settings);
        true
    });
    rt.settle_all();
    frame(&mut rt);
    let Command::SubmitChat(
        ticket,
        o,
        crate::desktop_common::contracts::ChatSubmission::Text(text),
    ) = commands.try_recv().unwrap()
    else {
        panic!("expected send");
    };
    assert_eq!(o, origin);
    assert_eq!(text, "pending send");
    rt.update_if(|s, tx| {
        s.apply_rendered(
            Update::ChatError(origin, "unrelated chat operation".into()),
            tx,
        )
    });
    frame(&mut rt);
    assert!(rt.state.chat.operations().message_pending());
    assert!(!rt.state.camera_controls_ready());
    assert!(!enabled(&rt));
    let baseline = rt.stats.rebuilds;
    rt.update_if(|s, tx| {
        s.apply_rendered(
            Update::ChatReceipt(uuid::Uuid::new_v4(), origin, Ok(())),
            tx,
        )
    });
    frame(&mut rt);
    assert_eq!(rt.stats.rebuilds, baseline);
    assert!(!enabled(&rt));
    rt.update_if(|s, tx| s.apply_rendered(Update::ChatReceipt(ticket, origin, Ok(())), tx));
    frame(&mut rt);
    assert!(rt.state.camera_controls_ready());
    assert!(enabled(&rt));
    assert!(rt.stats.rebuilds > baseline);
    println!(
        "hidden Sandbox -> Images: scope acquisition and matching send ack enable camera button; stale/unrelated events do not rebuild"
    );
}

#[test]
fn rune_reactivity_thumbnail_pump_has_explicit_ingress() {
    use super::super::features::chat::media::ThumbnailKey;
    use neuromita::timeline::domain::{TimelineAssetRef, TimelineMessagePart};
    let (mut state, mut commands) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    state.settings = Some(crate::desktop::settings_state::fixture());
    state.selection = Some(ChatSelection {
        character: CharacterId::Crazy,
        revision: 1,
    });
    state.navigate(Page::Sandbox);
    let origin = state.origin().unwrap();
    let assets = [
        TimelineAssetRef {
            digest: "a".repeat(64),
            size: 1,
            media_type: "image/png".into(),
        },
        TimelineAssetRef {
            digest: "b".repeat(64),
            size: 1,
            media_type: "image/png".into(),
        },
    ];
    let mut message = message(1, MessageRole::User);
    message.fields.insert(
        "content".into(),
        serde_json::to_value(
            assets
                .iter()
                .cloned()
                .map(|asset| TimelineMessagePart::Image { asset })
                .collect::<Vec<_>>(),
        )
        .unwrap(),
    );
    let id = message.event_id;
    assert!(state.apply(Update::Snapshot(
        origin,
        snapshot(1, 1, vec![], vec![message])
    )));
    let selection = state.chat.conversation().snapshot().unwrap().selection;
    let key = |part: usize| ThumbnailKey {
        event: id,
        part,
        asset: assets[part].clone(),
    };
    // Queue through actual visibility ingress; only one request can be outstanding.
    state.sandbox_thumbnail_visibility(Some(origin), selection, key(0), true);
    state.sandbox_thumbnail_visibility(Some(origin), selection, key(1), true);
    let ticket = match commands.try_recv().unwrap() {
        Command::ReadMessageImage(o, _, e, 0, ticket) => {
            assert_eq!(o, origin);
            assert_eq!(e, id);
            ticket
        }
        _ => panic!("expected thumbnail request"),
    };
    for i in 0..4 {
        state.apply(Update::GameLinkSessions(Some(i)));
        assert!(commands.try_recv().is_err());
    }
    assert!(!state.apply(Update::MessageImage(
        origin,
        uuid::Uuid::new_v4(),
        Err("wrong ticket".into())
    )));
    assert!(commands.try_recv().is_err());
    assert!(state.apply(Update::MessageImage(
        origin,
        ticket,
        Err("fixture decode".into())
    )));
    assert!(
        matches!(commands.try_recv().unwrap(), Command::ReadMessageImage(o, _, e, 1, _) if o == origin && e == id)
    );
    println!(
        "thumbnail pump: four unrelated observations and a stale receipt dispatch nothing; matching receipt advances next visible key"
    );
}

#[test]
#[ignore = "diagnostic CPU profile; run alone without strict paint/memo verification"]
fn sandbox_stream_ingress_frame_profile() {
    use std::time::Instant;
    fn percentile(values: &[u128], p: usize) -> u128 {
        let mut values = values.to_vec();
        values.sort_unstable();
        values[(values.len() - 1) * p / 100]
    }
    for count in [50, 10_000, 10_000, 50] {
        let mut state = State::fixture();
        state.preview = false;
        state.connection = Connection::Connected("fixture".into());
        state.settings = Some(crate::desktop::settings_state::fixture());
        state.selection = Some(ChatSelection {
            character: CharacterId::Crazy,
            revision: 1,
        });
        state.navigate(Page::Sandbox);
        let origin = state.origin().unwrap();
        let mut rt = Runtime::new(
            state,
            crate::desktop::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.add_font(
            include_bytes!("../../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        let history: Vec<_> = (0..count)
            .map(|i| {
                let mut m = message(100 + i as u128, MessageRole::User);
                m.content = format!("History fixture message {i} with text-only content.");
                m.fields.insert(
                    "content".into(),
                    serde_json::Value::String(m.content.clone()),
                );
                m
            })
            .collect();
        let mut current = request(
            1,
            CharacterId::Crazy,
            TurnIntent::Initiate,
            RequestState::Processing(ProcessingStage::GeneratingText),
        );
        let initial = snapshot(1, count as u64, vec![current.clone()], history);
        rt.update_if(|s, tx| s.apply_rendered(Update::Snapshot(origin, initial), tx));
        rt.frame(0.016);
        rt.settle_all();
        frame(&mut rt);
        let before = rt.stats.rebuilds;
        let version = rt.state.chat.conversation().history().version(true);
        let mut samples = [Vec::new(), Vec::new(), Vec::new()];
        let mut layout_nodes = Vec::new();
        let mut visits = Vec::new();
        let mut text = String::new();
        for tick in 0..40 {
            text.push_str(" steady streaming words");
            let req = Arc::make_mut(&mut current.snapshot);
            req.revision += 1;
            req.streamed_text = Some(text.clone().into());
            let start = Instant::now();
            let next = request_tick(
                rt.state.chat.conversation().snapshot().unwrap(),
                tick + 2,
                vec![current.clone()],
            );
            let built = Instant::now();
            rt.update_if(|s, tx| s.apply_rendered(Update::Snapshot(origin, next), tx));
            let admitted = Instant::now();
            rt.frame(0.05);
            let rendered = Instant::now();
            assert_eq!(
                rt.state.chat.conversation().history().version(true),
                version
            );
            if tick >= 8 {
                samples[0].push((built - start).as_micros());
                samples[1].push((admitted - built).as_micros());
                samples[2].push((rendered - admitted).as_micros());
                layout_nodes.push(rt.stats.layout_total_nodes);
                visits.push(rt.stats.layout_solver_visits);
            }
        }
        let rebuilt = rt.stats.rebuilds - before;
        assert!(
            rebuilt < 40,
            "stream-local path should avoid most root rebuilds"
        );
        assert_eq!(
            super::sandbox_reactivity::text(&rt, "sandbox-streamed-label").as_deref(),
            Some(text.as_str())
        );
        assert_eq!(
            rt.state.chat.conversation().streaming_content().unwrap().1,
            text
        );
        let mounted = rt
            .elements()
            .iter()
            .filter(|e| {
                !e.exiting
                    && e.key
                        .as_deref()
                        .is_some_and(|k| uuid::Uuid::parse_str(k).is_ok())
            })
            .count();
        assert!(mounted < 250);
        println!(
            "shared-stream-profile rows={count} samples=32 root_rebuilds={rebuilt} splices={} fallbacks={} mounted={mounted} layout_nodes_max={} solver_visits_max={} snapshot_us_p50/p95={}/{} ingress_us_p50/p95={}/{} frame_us_p50/p95={}/{}",
            rt.retained_stats().splices,
            rt.retained_stats().fallbacks,
            layout_nodes.iter().max().unwrap(),
            visits.iter().max().unwrap(),
            percentile(&samples[0], 50),
            percentile(&samples[0], 95),
            percentile(&samples[1], 50),
            percentile(&samples[1], 95),
            percentile(&samples[2], 50),
            percentile(&samples[2], 95)
        );
    }
}

fn stream_runtime(
    viewport: (f32, f32),
    scale: f32,
    count: usize,
) -> (Runtime<State>, ChatOrigin, RequestView) {
    let mut state = State::fixture();
    state.preview = false;
    state.connection = Connection::Connected("fixture".into());
    state.settings = Some(crate::desktop::settings_state::fixture());
    state.selection = Some(ChatSelection {
        character: CharacterId::Crazy,
        revision: 1,
    });
    state.navigate(Page::Sandbox);
    let origin = state.origin().unwrap();
    let mut rt = Runtime::new(state, crate::desktop::view, viewport, Env::new(true, scale));
    rt.add_font(include_bytes!("../../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice());
    let history = (0..count)
        .map(|i| {
            let mut m = message(100 + i as u128, MessageRole::User);
            m.content = format!("History fixture message {i} with text-only content.");
            m.fields.insert(
                "content".into(),
                serde_json::Value::String(m.content.clone()),
            );
            m
        })
        .collect();
    let current = request(
        1,
        CharacterId::Crazy,
        TurnIntent::Initiate,
        RequestState::Processing(ProcessingStage::GeneratingText),
    );
    rt.update_if(|s, tx| {
        s.apply_rendered(
            Update::Snapshot(
                origin,
                snapshot(1, count as u64, vec![current.clone()], history),
            ),
            tx,
        )
    });
    rt.frame(0.016);
    rt.settle_all();
    rt.frame(0.016);
    (rt, origin, current)
}

#[test]
fn game_request_progress_tracks_retrieval_until_model_generation() {
    use neuromita::knowledge::history_selection::RetrievalStage::*;
    let (mut rt, origin, mut current) = stream_runtime((1120.0, 680.0), 1.0, 1);
    current.metadata.source = RequestSource::Game(uuid::Uuid::new_v4());
    let mut labels = std::collections::BTreeSet::new();
    for (index, stage) in [
        Some(WaitingForModels),
        Some(EmbeddingQuery),
        Some(EmbeddingDocuments),
        Some(Reranking),
        None,
    ]
    .into_iter()
    .enumerate()
    {
        let r = Arc::make_mut(&mut current.snapshot);
        r.metadata = current.metadata.clone();
        r.revision = 2 + index as u64;
        r.retrieval_stage = stage;
        let mut next = request_tick(
            rt.state.chat.conversation().snapshot().unwrap(),
            r.revision,
            vec![current.clone()],
        );
        next.read_only = true;
        next.hardcore = true;
        rt.update_if(|s, tx| s.apply_rendered(Update::Snapshot(origin, next), tx));
        frame(&mut rt);
        assert!(rt.state.all_mitas_history());
        let label = text(&rt, "game-request-phase").expect("visible progress");
        assert!(!label.is_empty() && labels.insert(label), "{stage:?}");
    }
}

#[test]
fn all_mitas_explains_how_to_enable_the_composer() {
    let (mut rt, _, _) = stream_runtime((1120.0, 680.0), 1.0, 1);
    for all in [true, false] {
        rt.update(|s, _| s.sandbox_ui.set_all_mitas_history(all));
        rt.frame(0.016);
        rt.settle_all();
        frame(&mut rt);
        assert_eq!(rt.presented("sandbox-choose-mita").is_some(), all);
        assert_eq!(rt.presented("chat-composer").is_some(), !all);
    }
}

#[test]
fn game_request_progress_tracks_text_and_voice_without_sandbox_actions() {
    let (mut rt, origin, mut current) = stream_runtime((1120.0, 680.0), 1.0, 1);
    let game = RequestSource::Game(uuid::Uuid::new_v4());
    for (revision, source, stage, visible) in [
        (
            2,
            RequestSource::Presenter,
            ProcessingStage::GeneratingText,
            false,
        ),
        (3, game, ProcessingStage::GeneratingText, true),
        (
            4,
            game,
            ProcessingStage::GeneratingVoice {
                text: "Ответ".into(),
                event_id: EventId::new(),
            },
            true,
        ),
    ] {
        current.metadata.source = source;
        let r = Arc::make_mut(&mut current.snapshot);
        r.metadata = current.metadata.clone();
        r.revision = revision;
        r.state = RequestState::Processing(stage);
        let mut next = request_tick(
            rt.state.chat.conversation().snapshot().unwrap(),
            revision,
            vec![current.clone()],
        );
        next.read_only = true;
        next.hardcore = true;
        rt.update_if(|s, tx| s.apply_rendered(Update::Snapshot(origin, next), tx));
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert!(rt.state.all_mitas_history());
        assert_eq!(
            rt.presented("game-request-progress").is_some(),
            visible,
            "revision {revision}"
        );
        assert!(rt.presented("sandbox-choose-mita").is_none());
        assert!(rt.presented("chat-composer").is_none());
        assert!(rt.presented("sandbox-request-status").is_none());
        assert_eq!(
            text(&rt, &pending_text_key(current.metadata.id)).as_deref(),
            (revision == 4).then_some("Ответ")
        );
    }
    let next = request_tick(rt.state.chat.conversation().snapshot().unwrap(), 5, vec![]);
    rt.update_if(|s, tx| s.apply_rendered(Update::Snapshot(origin, next), tx));
    rt.frame(0.016);
    rt.settle_all();
    rt.frame(0.016);
    assert!(rt.presented("game-request-progress").is_none());
    assert!(
        rt.presented(&pending_text_key(current.metadata.id))
            .is_none()
    );
}

fn stream_tick(
    rt: &mut Runtime<State>,
    origin: ChatOrigin,
    current: &mut RequestView,
    value: &str,
    force_root: bool,
) {
    let r = Arc::make_mut(&mut current.snapshot);
    r.revision += 1;
    r.streamed_text = Some(value.into());
    let revision = r.revision;
    let next = request_tick(
        rt.state.chat.conversation().snapshot().unwrap(),
        revision,
        vec![current.clone()],
    );
    rt.update_if(|s, tx| s.apply_rendered(Update::Snapshot(origin, next), tx) || force_root);
    rt.frame(0.05);
}

#[test]
fn rune_reactivity_streamed_label_retained_matches_root_oracle() {
    for (viewport, scale) in [((1440.0, 900.0), 1.0), ((1120.0, 680.0), 1.25)] {
        let (mut local, origin, mut request) = stream_runtime(viewport, scale, 0);
        let (mut oracle, oracle_origin, mut oracle_request) = stream_runtime(viewport, scale, 0);
        let before = local.stats.rebuilds;
        let mut value = String::new();
        let mut reveals = 0;
        for i in 0..40 {
            value.push_str(if i % 2 == 0 {
                " потоковая строка"
            } else {
                " streaming text"
            });
            stream_tick(&mut local, origin, &mut request, &value, false);
            stream_tick(
                &mut oracle,
                oracle_origin,
                &mut oracle_request,
                &value,
                true,
            );
            let get = |rt: &Runtime<State>, k: &str| {
                rt.elements()
                    .into_iter()
                    .find(|e| !e.exiting && e.key.as_deref() == Some(k))
                    .unwrap_or_else(|| panic!("missing {k}"))
            };
            let a = get(&local, "sandbox-streamed-label");
            let b = get(&oracle, "sandbox-streamed-label");
            assert_eq!(a.text.as_deref(), Some(value.as_str()));
            assert_eq!(a.text, b.text);
            assert_eq!(a.revealing, b.revealing, "reveal diverged at {i}");
            assert_eq!(a.wrap, b.wrap);
            reveals += usize::from(a.revealing);
            for k in [
                "sandbox-streamed-label",
                "sandbox-streamed-text",
                "sandbox-request-growth",
                "chat-input",
                "chat-send",
            ] {
                let a = get(&local, k);
                let b = get(&oracle, k);
                assert!(
                    a.target
                        .iter()
                        .zip(b.target)
                        .all(|(a, b)| (a - b).abs() <= 0.25),
                    "target diverged {k} at {i}: {:?} vs {:?}",
                    a.target,
                    b.target
                );
            }
        }
        assert!(reveals > 0);
        assert!(local.retained_stats().splices > 0);
        assert!(local.retained_stats().fallbacks > 0);
        assert!(local.stats.rebuilds - before < 40);
        let last = local.state.sandbox_ui.stream_region.mount_token().unwrap();
        println!(
            "stream oracle scale={scale} rebuilds={} splices={} fallbacks={} reveal_frames={reveals} last_fallback={:?}",
            local.stats.rebuilds - before,
            local.retained_stats().splices,
            local.retained_stats().fallbacks,
            local.retained_stats().last_fallback
        );
        local.update_if(|s, _| {
            s.navigate(Page::Home);
            true
        });
        local.frame(0.016);
        local.settle_all();
        local.frame(0.016);
        assert!(!last.invalidate());
        let hidden = local.stats.rebuilds;
        stream_tick(&mut local, origin, &mut request, "latest hidden", false);
        assert_eq!(local.stats.rebuilds, hidden);
        local.update_if(|s, _| {
            s.navigate(Page::Sandbox);
            true
        });
        local.frame(0.016);
        local.settle_all();
        local.frame(0.016);
        assert_eq!(
            text(&local, "sandbox-streamed-label").as_deref(),
            Some("latest hidden")
        );
        let stale = ChatOrigin {
            selection_revision: origin.selection_revision - 1,
            ..origin
        };
        stream_tick(&mut local, stale, &mut request, "must not appear", false);
        assert_eq!(
            text(&local, "sandbox-streamed-label").as_deref(),
            Some("latest hidden")
        );
    }
}

#[test]
#[ignore = "detached reader exercises known upstream PaintKeep scroll mismatch; run explicitly in diagnostic mode"]
fn rune_reactivity_streamed_label_detached_reader_keeps_anchor() {
    let (mut rt, origin, mut request) = stream_runtime((1440.0, 900.0), 1.0, 1000);
    stream_tick(&mut rt, origin, &mut request, "start", false);
    rt.frame(0.016);
    rt.settle_all();
    rt.frame(0.016);
    let key = uuid::Uuid::from_u128(600).to_string();
    rt.update_if(|_, tx| {
        tx.scroll_center_in_instant("chat-scroll", &key);
        true
    });
    for _ in 0..20 {
        rt.frame(0.016);
    }
    let before = rt.presented(&key).expect("detached reader").0[1];
    assert!(!rt.state.sandbox_ui.chat_at_bottom);
    let mut value = "start".to_owned();
    for _ in 0..30 {
        value.push_str(" appended words");
        stream_tick(&mut rt, origin, &mut request, &value, false);
        assert!(!rt.state.sandbox_ui.chat_at_bottom);
        let after = rt.presented(&key).expect("detached reader after update").0[1];
        assert!(
            (before - after).abs() <= 0.25,
            "detached anchor moved: {before} -> {after}"
        );
    }
    println!(
        "stream detached reader y={before} splices={} fallbacks={}",
        rt.retained_stats().splices,
        rt.retained_stats().fallbacks
    );
    rt.update_if(|_, tx| {
        tx.scroll_to_bottom_instant("chat-scroll");
        true
    });
    rt.frame(0.016);
    rt.settle_all();
    rt.frame(0.016);
    assert!(rt.state.sandbox_ui.chat_at_bottom);
    assert_eq!(
        text(&rt, "sandbox-streamed-label").as_deref(),
        Some(value.as_str())
    );
}

#[test]
fn rune_reactivity_streamed_label_selection_and_layout_signature() {
    for (viewport, scale) in [((1440.0, 900.0), 1.0), ((1120.0, 680.0), 1.25)] {
        let (mut rt, origin, mut request) = stream_runtime(viewport, scale, 0);
        let initial = "selectable sample";
        stream_tick(&mut rt, origin, &mut request, initial, false);
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let r = rt.presented("sandbox-streamed-label").unwrap().0;
        let clipboard = rune::clipboard::memory();
        rt.use_clipboard(&clipboard);
        let (x0, y) = (r[0] + 1.0, r[1] + r[3] * 0.5);
        let x1 = r[0] + r[2] - 1.0;
        rt.pointer_move(x0, y);
        rt.pointer_down(x0, y);
        rt.pointer_move(x1, y);
        rt.pointer_up(x1, y);
        rt.frame(0.016);
        let selected = rt.selected_text().expect("selectable streamed text");
        assert!(!selected.is_empty() && initial.contains(&selected));
        let copy = |rt: &mut Runtime<State>| {
            rt.key(rune::KeyEvent {
                key: rune::Key::Command('c'),
                mods: rune::Mods {
                    cmd: true,
                    ctrl: true,
                    ..Default::default()
                },
            });
            rt.frame(0.016);
        };
        copy(&mut rt);
        assert_eq!(
            clipboard.text().as_deref().map(|s| s.as_str()),
            Some(selected.as_str())
        );
        let next = format!("{initial} appended");
        stream_tick(&mut rt, origin, &mut request, &next, false);
        let after = rt.selected_text();
        if let Some(selected) = &after {
            assert!(next.contains(selected));
            copy(&mut rt);
            assert_eq!(
                clipboard.text().as_deref().map(|s| s.as_str()),
                Some(selected.as_str())
            );
        }
        println!("stream-selection scale={scale} before={selected:?} after={after:?}");
        for (i,value) in ["Hi", "A short line of text.", "A long sentence with many words. ", "Another line\nwith Unicode Мита and emoji 😀", "Long uninterrupted abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyz"].into_iter().enumerate() {
            let value=if i==2 { value.repeat(12) } else { value.into() };
            stream_tick(&mut rt,origin,&mut request,&value,false);
            rt.frame(0.016); rt.settle_all(); rt.frame(0.016);
            assert_eq!(text(&rt,"sandbox-streamed-label").as_deref(),Some(value.as_str()));
            let el=rt.elements().into_iter().find(|e|e.key.as_deref()==Some("sandbox-streamed-label")&&!e.exiting).unwrap();
            assert!(el.wrap);
            let bubble=rt.presented("sandbox-streamed-text").unwrap().0;
            let input=rt.presented("chat-input").unwrap().0;
            assert!(el.rect[2]<=bubble[2] && el.rect[3]<=bubble[3]);
            assert!(el.rect[1]+el.rect[3] <= input[1]);
            println!("stream-layout scale={scale} case={i} bubble={bubble:?} label={:?} text={:?} input={input:?}",el.rect,el.text_size);
        }
    }
}

#[test]
fn rune_reactivity_streamed_label_admission_requires_stable_structure_and_payload() {
    let mut ui = ConversationUi::default();
    let mut current = request(
        1,
        CharacterId::Crazy,
        TurnIntent::Initiate,
        RequestState::Processing(ProcessingStage::GeneratingText),
    );
    let tick = |ui: &mut ConversationUi,
                current: &mut RequestView,
                value: &str,
                change: fn(&mut ConversationSnapshot)| {
        let r = Arc::make_mut(&mut current.snapshot);
        r.revision += 1;
        r.streamed_text = Some(value.into());
        let mut next = request_tick(ui.snapshot().unwrap(), r.revision, vec![current.clone()]);
        change(&mut next);
        ui.observe(next)
    };
    assert!(
        !ui.observe(snapshot(1, 0, vec![current.clone()], vec![]))
            .stream_text_only
    );
    assert!(!tick(&mut ui, &mut current, "first", |_| {}).stream_text_only);
    assert!(tick(&mut ui, &mut current, "first more", |_| {}).stream_text_only);
    assert!(
        !tick(&mut ui, &mut current, "new payload", |s| s.messages =
            Arc::new(s.messages.as_ref().clone()))
        .stream_text_only
    );
    assert!(!tick(&mut ui, &mut current, "new fence", |s| s.at.through += 1).stream_text_only);
    assert!(
        !tick(&mut ui, &mut current, "new model", |s| s.model =
            Ok("changed".into()))
        .stream_text_only
    );
    assert!(!tick(&mut ui, &mut current, "", |_| {}).stream_text_only);
}

#[test]
fn sandbox_sparse_history_mutations_preserve_reader_and_removed_menu_fences() {
    sparse_history_scenario(false, false);
}

type PaintTrace = Vec<(usize, Vec<rune::render::Instance>)>;

fn sparse_history_scenario(copy: bool, record: bool) -> PaintTrace {
    use neuromita::timeline::{MessageHistory, conversation::ConversationSpeaker};
    let (mut rt, origin, _) = stream_runtime((1440.0, 900.0), 1.0, 1000);
    rt.set_paint_keep_copies(copy);
    let trace = std::cell::RefCell::new(Vec::new());
    let capture = |rt: &Runtime<State>| {
        if record {
            trace
                .borrow_mut()
                .push((rt.paint_keep_mismatches(), rt.instances().to_vec()));
        }
    };
    let current = rt.state.chat.conversation().snapshot().unwrap();
    let full: Arc<MessageHistory> = Arc::new(
        current
            .messages
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let mut m = m.clone();
                if i == 501 {
                    Arc::make_mut(&mut m).role = MessageRole::System;
                }
                m
            })
            .collect(),
    );
    let target = full[500].event_id;
    let system = full[501].event_id;
    let mut markers = neuromita::presentation::ParticipantHistory::new();
    for (index, character) in [
        (0, CharacterId::Crazy),
        (5, CharacterId::Kind),
        (6, CharacterId::Crazy),
        (501, CharacterId::Kind),
    ] {
        markers.insert(
            full[index].event_id,
            [
                ConversationSpeaker::Player,
                ConversationSpeaker::Character(character),
            ]
            .into_iter()
            .collect(),
        );
    }
    let markers = Arc::new(markers);
    let publish = |rt: &mut Runtime<State>, messages: Arc<MessageHistory>| {
        let current = rt.state.chat.conversation().snapshot().unwrap();
        let mut next = request_tick(current, current.requests.revision + 1, Vec::new());
        next.at.through += 1;
        next.actionable_messages = Arc::new(messages.iter().map(|m| m.event_id).collect());
        next.messages = messages;
        next.participants = markers.clone();
        rt.update_if(|s, tx| s.apply_rendered(Update::Snapshot(origin, next), tx));
        for _ in 0..16 {
            rt.frame(0.016);
            capture(rt);
        }
    };
    rt.update(|s, _| {
        Arc::make_mut(s.settings.as_mut().unwrap())
            .values
            .interface
            .chat_presentation
            .show_system_messages = true
    });
    publish(&mut rt, full.clone());
    let target_key = target.0.to_string();
    rt.update(|_, tx| tx.scroll_center_in_instant("chat-scroll", &target_key));
    for _ in 0..16 {
        rt.frame(0.016);
        capture(&rt);
    }
    assert!(!rt.state.sandbox_ui.chat_at_bottom);
    let before = rt.presented(&target_key).expect("detached reader").0[1];
    let mut hidden = (*full).clone();
    hidden.remove(5);
    let old_version = rt.state.chat.conversation().history().version(true);
    publish(&mut rt, Arc::new(hidden));
    assert_ne!(
        rt.state.chat.conversation().history().version(true),
        old_version
    );
    assert!(
        rt.state
            .chat
            .conversation()
            .history()
            .message_index(full[5].event_id)
            .is_none()
    );
    let after = rt.presented(&target_key).expect("reader after hide").0[1];
    assert!(
        (before - after).abs() < 2.0,
        "hide moved detached reader: {before} -> {after}"
    );
    publish(&mut rt, full.clone());
    let restored = rt.presented(&target_key).expect("reader after restore").0[1];
    assert!(
        (before - restored).abs() < 2.0,
        "restore moved detached reader: {before} -> {restored}"
    );
    assert_eq!(
        rt.state.chat.conversation().history().message_index(target),
        Some(500)
    );
    let system_key = system.0.to_string();
    let marker_key = format!("sandbox-participants-{}", system.0);
    assert!(rt.presented(&system_key).is_some());
    assert!(rt.presented(&marker_key).is_some());
    rt.update(|s, _| {
        Arc::make_mut(s.settings.as_mut().unwrap())
            .values
            .interface
            .chat_presentation
            .show_system_messages = false
    });
    for _ in 0..16 {
        rt.frame(0.016);
        capture(&rt);
    }
    assert!(rt.find(&system_key).is_none());
    assert!(rt.find(&marker_key).is_some());
    assert!(rt.presented(&target_key).is_some());
    let bubble = format!("sandbox-bubble-{}-0", target.0);
    let (x, y) = rt.find(&bubble).expect("target bubble");
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    for _ in 0..4 {
        rt.frame(0.016);
        capture(&rt);
    }
    assert!(
        rt.state
            .sandbox_ui
            .messages
            .menu
            .as_ref()
            .is_some_and(|(event, _, _)| *event == target)
    );
    let mut hidden = (*full).clone();
    hidden.remove(500);
    publish(&mut rt, Arc::new(hidden));
    assert!(rt.state.sandbox_ui.messages.menu.is_none());
    assert!(
        rt.state
            .chat
            .conversation()
            .history()
            .message_index(target)
            .is_none()
    );
    assert!(rt.find("sandbox-message-copy").is_none());
    publish(&mut rt, full.clone());
    assert_eq!(
        rt.state.chat.conversation().history().message_index(target),
        Some(500)
    );
    assert!(rt.state.sandbox_ui.messages.menu.is_none());
    if record {
        let repeat_anchor = rt.presented(&target_key).expect("repeat reader").0[1];
        for _ in 0..8 {
            let mut hidden = (*full).clone();
            hidden.remove(5);
            publish(&mut rt, Arc::new(hidden));
            publish(&mut rt, full.clone());
            let after = rt.presented(&target_key).expect("repeat reader restored").0[1];
            assert!(
                (repeat_anchor - after).abs() < 2.0,
                "repeat reader moved: {repeat_anchor} -> {after}"
            );
        }
    }
    println!(
        "sparse hide/restore reader y: {before} -> {after} -> {restored}; system filter preserves marker; removed menu fenced"
    );
    trace.into_inner()
}

#[test]
#[ignore = "diagnose actual-copy discrepancies separately with RUNE_PAINT_KEEP_STRICT=0"]
fn sandbox_sparse_history_actual_copy_diagnostic() {
    let a = sparse_history_scenario(false, true);
    let b = sparse_history_scenario(true, true);
    assert_eq!(a.len(), b.len());
    let mut previous = 0;
    let mut count_mismatch = 0;
    let mut geometry = 0;
    let mut other = 0;
    let mut over_limit = 0;
    let mut max = 0.0_f64;
    let mut cycle_max = [0.0_f64; 8];
    let mut cycle_over = [0_usize; 8];
    for (frame, ((strict_mismatches, fresh), (_, copied))) in a.iter().zip(&b).enumerate() {
        let verify_changed = *strict_mismatches != previous;
        previous = *strict_mismatches;
        if fresh.len() != copied.len() {
            count_mismatch += 1;
            if verify_changed {
                println!(
                    "SPARSE frame={frame} verifier={strict_mismatches} instance-count fresh={} copied={}",
                    fresh.len(),
                    copied.len()
                );
            }
            continue;
        }
        let mut frame_diff = 0;
        for (index, (x, y)) in fresh.iter().zip(copied).enumerate() {
            let triangle = x.params[1] == rune::render::KIND_TRIANGLE
                && y.params[1] == rune::render::KIND_TRIANGLE;
            for (field, av, bv) in [
                ("rect", x.rect, y.rect),
                ("radii", x.radii, y.radii),
                ("fill", x.fill, y.fill),
                ("border", x.border, y.border),
                ("params", x.params, y.params),
                ("uv", x.uv, y.uv),
                ("clip", x.clip, y.clip),
            ] {
                for i in 0..4 {
                    if av[i].to_bits() == bv[i].to_bits() {
                        continue;
                    }
                    frame_diff += 1;
                    let is_geom = triangle
                        && match field {
                            "rect" | "radii" => i == 1 || i == 3,
                            "uv" => i == 1,
                            _ => false,
                        };
                    let delta = (f64::from(av[i]) - f64::from(bv[i])).abs();
                    if is_geom && delta.is_finite() {
                        geometry += 1;
                        max = max.max(delta);
                        if delta > 0.00005 {
                            over_limit += 1;
                        }
                        if frame >= 116 {
                            let cycle = (frame - 116) / 32;
                            cycle_max[cycle] = cycle_max[cycle].max(delta);
                            if delta > 0.00005 {
                                cycle_over[cycle] += 1;
                            }
                        }
                    } else {
                        other += 1;
                    }
                    if verify_changed && frame_diff <= 12 {
                        println!(
                            "SPARSE frame={frame} instance={index} kind={} field={field}[{i}] fresh={} copied={} delta={delta}",
                            x.params[1], av[i], bv[i]
                        );
                    }
                }
            }
            if x.fade != y.fade {
                other += 1;
                frame_diff += 1;
                if verify_changed && frame_diff <= 12 {
                    println!(
                        "SPARSE frame={frame} instance={index} fade {:?} != {:?}",
                        x.fade, y.fade
                    );
                }
            }
        }
        if verify_changed {
            println!(
                "SPARSE frame={frame} verifier={strict_mismatches} differing_fields={frame_diff}"
            );
        }
    }
    println!("SPARSE repeat cycle_max={cycle_max:?} cycle_over={cycle_over:?}");
    println!(
        "SPARSE summary frames={} verify_mismatches={previous} count_mismatch={count_mismatch} geometry={geometry} other={other} max={max:.12} over_limit={over_limit}",
        a.len()
    );
}

#[test]
fn rune_reactivity_confirmation_admits_only_matching_visible_transition() {
    use super::super::features::chat::{ChangeKind, ChangePhase};
    use neuromita::presentation::ConversationChange;
    let mut state = State::fixture();
    state.preview = false;
    state.connection = Connection::Connected("fixture".into());
    state.settings = Some(crate::desktop::settings_state::fixture());
    state.selection = Some(ChatSelection {
        character: CharacterId::Crazy,
        revision: 1,
    });
    let origin = state.origin().unwrap();
    let ticket = uuid::Uuid::new_v4();
    let current = snapshot(1, 0, vec![], vec![]);
    let fence = neuromita::request::TimelineFence {
        at: current.at,
        selection: current.selection,
    };
    state
        .chat
        .operations_mut()
        .begin_change(ticket, origin, fence, ChangeKind::Reset);
    let mut rt = Runtime::new(
        state,
        crate::desktop::view,
        (1440.0, 900.0),
        Env::new(true, 1.0),
    );
    rt.add_font(include_bytes!("../../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice());
    rt.settle_all();
    frame(&mut rt);
    let before = rt.stats.rebuilds;
    let preview = |rt: &mut Runtime<State>, id, op| {
        rt.update_if(|s, tx| {
            s.apply_rendered(Update::ChangePreviewReceipt(id, origin, Ok((op, 3))), tx)
        });
        frame(rt);
    };
    preview(
        &mut rt,
        uuid::Uuid::new_v4(),
        ConversationChange::ResetContext,
    );
    preview(&mut rt, ticket, ConversationChange::ClearMessages);
    assert_eq!(
        rt.state.chat.operations().change().unwrap().phase,
        ChangePhase::Preview
    );
    preview(&mut rt, ticket, ConversationChange::ResetContext);
    assert_eq!(
        rt.state.chat.operations().change().unwrap().phase,
        ChangePhase::Confirm(3)
    );
    assert_eq!(rt.stats.rebuilds, before);
    rt.update(|s, _| {
        s.navigate(Page::Sandbox);
        let flow = s.chat.operations().change().unwrap();
        s.chat.operations_mut().record_decision(flow, true);
    });
    rt.settle_all();
    frame(&mut rt);
    let before = rt.stats.rebuilds;
    preview(&mut rt, ticket, ConversationChange::ResetContext);
    let decision = |rt: &mut Runtime<State>, id, owner| {
        rt.update_if(|s, tx| {
            s.apply_rendered(Update::ChangeDecisionReceipt(id, owner, Ok(())), tx)
        });
        frame(rt);
    };
    decision(&mut rt, uuid::Uuid::new_v4(), origin);
    decision(
        &mut rt,
        ticket,
        ChatOrigin {
            selection_revision: 0,
            ..origin
        },
    );
    assert_eq!(rt.stats.rebuilds, before);
    decision(&mut rt, ticket, origin);
    assert!(rt.state.chat.operations().change().is_none());
    assert!(rt.stats.rebuilds > before);
}

#[test]
fn rune_reactivity_structured_memo_tracks_payload_expansion_and_scope() {
    use neuromita::{
        character::{AcceptedReplyDetails, AcceptedReplyEffect},
        settings::StructuredDisplayMode,
        turn::ResponseSegment,
    };
    let mut state = State::fixture();
    state.preview = false;
    state.connection = Connection::Connected("fixture".into());
    state.settings = Some(crate::desktop::settings_state::fixture());
    Arc::make_mut(state.settings.as_mut().unwrap())
        .values
        .interface
        .structured_display = StructuredDisplayMode::Brief;
    state.selection = Some(ChatSelection {
        character: CharacterId::Crazy,
        revision: 1,
    });
    state.navigate(Page::Sandbox);
    let origin = state.origin().unwrap();
    let mut rt = Runtime::new(
        state,
        crate::desktop::view,
        (1440.0, 900.0),
        Env::new(true, 1.0),
    );
    rt.add_font(include_bytes!("../../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice());
    let mut reply = message(101, MessageRole::Assistant);
    reply.speaker = Some("Crazy".into());
    reply.kind = EventKind::CharacterMessage;
    reply.content = "first-segment".into();
    let id = reply.event_id;
    reply.fields.insert(
        "content".into(),
        serde_json::to_value(vec![ResponseSegment {
            text: "first-segment".into(),
            emotions: vec!["joy".into()],
            ..Default::default()
        }])
        .unwrap(),
    );
    let mut next = snapshot(1, 101, vec![], vec![reply]);
    Arc::make_mut(&mut next.accepted_replies).insert(
        id,
        AcceptedReplyDetails {
            state_change: None,
            effects: vec![AcceptedReplyEffect::ReminderToolResult(
                "first-effect".into(),
            )],
        },
    );
    rt.update_if(|s, tx| s.apply_rendered(Update::Snapshot(origin, next), tx));
    frame(&mut rt);
    rt.settle_all();
    frame(&mut rt);
    let key = format!("sandbox-structured-{}", id.0);
    let body = format!("sandbox-structured-body-{}", id.0);
    assert!(rt.presented(&key).is_some());
    assert!(rt.presented(&body).is_none());
    let collapsed = rt.state.message_expansion(id, false);
    let mut settings = rt.state.settings.as_deref().unwrap().clone();
    let update = |settings: &neuromita::settings::SettingsSnapshot| {
        Update::Administration(Box::new(
            crate::desktop_common::contracts::AdministrationSnapshot {
                settings: Arc::new(settings.clone()),
                presets: neuromita::presentation::PresetsView {
                    assignments: Default::default(),
                    revision: 20,
                    records: vec![],
                    providers: vec![],
                    parameters: vec![],
                },
                prompt_sets: vec![],
            },
        ))
    };
    settings.revision += 1;
    settings
        .values
        .interface
        .chat_presentation
        .structured_expanded_by_default = true;
    rt.update_if(|s, tx| s.apply_rendered(update(&settings), tx));
    frame(&mut rt);
    rt.settle_all();
    frame(&mut rt);
    assert!(rt.presented(&body).is_some());
    settings.revision += 1;
    settings
        .values
        .interface
        .chat_presentation
        .structured_expanded_by_default = false;
    rt.update_if(|s, tx| s.apply_rendered(update(&settings), tx));
    frame(&mut rt);
    rt.settle_all();
    frame(&mut rt);
    assert!(rt.presented(&body).is_none());
    assert_ne!(rt.state.message_expansion(id, false), collapsed);
    rt.update(|_, tx| tx.focus(&key, true));
    frame(&mut rt);
    rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: Default::default(),
    });
    frame(&mut rt);
    rt.settle_all();
    frame(&mut rt);
    assert!(rt.state.sandbox_ui.messages.expanded(id));
    assert!(rt.presented(&body).is_some());
    let contains = |rt: &Runtime<State>, value: &str| {
        rt.elements()
            .iter()
            .any(|e| !e.exiting && e.text.as_deref().is_some_and(|t| t.contains(value)))
    };
    assert!(contains(&rt, "first-segment"));
    assert!(!contains(&rt, "first-effect"));
    rt.update(|s, _| {
        s.chat.conversation_fixture().edit_snapshot(|v| {
            let mut m = (*v.messages[0]).clone();
            m.content = "second-segment".into();
            m.fields.insert(
                "content".into(),
                serde_json::to_value(vec![ResponseSegment {
                    text: "second-segment".into(),
                    emotions: vec!["sadness".into()],
                    ..Default::default()
                }])
                .unwrap(),
            );
            v.messages = Arc::new(vec![Arc::new(m)].into_iter().collect());
            Arc::make_mut(&mut v.accepted_replies).insert(
                id,
                AcceptedReplyDetails {
                    state_change: None,
                    effects: vec![AcceptedReplyEffect::ReminderToolResult(
                        "second-effect".into(),
                    )],
                },
            );
        })
    });
    frame(&mut rt);
    rt.settle_all();
    frame(&mut rt);
    assert!(contains(&rt, "second-segment"));
    assert!(!contains(&rt, "first-segment"));
    assert!(!contains(&rt, "second-effect"));
    assert!(!contains(&rt, "first-effect"));
    rt.update(|s, _| {
        Arc::make_mut(s.settings.as_mut().unwrap())
            .values
            .interface
            .structured_display = StructuredDisplayMode::Json
    });
    frame(&mut rt);
    rt.settle_all();
    frame(&mut rt);
    assert!(!contains(&rt, "second-effect"));
    let old = crate::desktop::sandbox_messages::MessageScope::new(
        &rt.state,
        rt.state.chat.conversation().snapshot().unwrap(),
    );
    assert!(old.message(&rt.state, id).is_some());
    rt.update(|s, _| s.navigate(Page::Home));
    frame(&mut rt);
    rt.update(|s, _| s.navigate(Page::Sandbox));
    frame(&mut rt);
    rt.settle_all();
    frame(&mut rt);
    assert!(!old.current(&rt.state));
    assert!(old.message(&rt.state, id).is_none());
    rt.update(|s, tx| {
        Arc::make_mut(s.settings.as_mut().unwrap())
            .values
            .interface
            .chat_presentation
            .show_system_messages = true;
        s.chat.conversation_fixture().edit_snapshot(|v| {
            Arc::make_mut(&mut v.messages).push(Arc::new(message(102, MessageRole::System)));
        });
        tx.scroll_to_bottom_instant("chat-scroll");
    });
    frame(&mut rt);
    rt.settle_all();
    frame(&mut rt);
    let system = EventId(uuid::Uuid::from_u128(102));
    let (x, y) = rt.find(&format!("sandbox-bubble-{}-0", system.0)).unwrap();
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    frame(&mut rt);
    rt.settle_all();
    frame(&mut rt);
    assert!(
        rt.state
            .sandbox_ui
            .messages
            .menu
            .as_ref()
            .is_some_and(|m| m.0 == system)
    );
    let mut settings = rt.state.settings.as_deref().unwrap().clone();
    let update = |settings: &neuromita::settings::SettingsSnapshot| {
        Update::Administration(Box::new(
            crate::desktop_common::contracts::AdministrationSnapshot {
                settings: Arc::new(settings.clone()),
                presets: neuromita::presentation::PresetsView {
                    assignments: Default::default(),
                    revision: 20,
                    records: vec![],
                    providers: vec![],
                    parameters: vec![],
                },
                prompt_sets: vec![],
            },
        ))
    };
    settings.revision += 1;
    settings
        .values
        .interface
        .chat_presentation
        .show_system_messages = false;
    rt.update_if(|s, tx| s.apply_rendered(update(&settings), tx));
    frame(&mut rt);
    rt.settle_all();
    frame(&mut rt);
    assert!(rt.state.sandbox_ui.messages.menu.is_none());
    settings.revision += 1;
    settings
        .values
        .interface
        .chat_presentation
        .show_system_messages = true;
    rt.update_if(|s, tx| s.apply_rendered(update(&settings), tx));
    frame(&mut rt);
    rt.settle_all();
    frame(&mut rt);
    assert!(rt.state.sandbox_ui.messages.menu.is_none());
    assert!(rt.find("sandbox-message-copy").is_none());
    println!(
        "structured keyboard disclosure, updated text and hidden applied effects, JSON mode, navigation fence and filtered menu lifecycle verified"
    );
}

fn mixed_history_message(i: usize) -> ProjectedMessage {
    use neuromita::{
        timeline::domain::{TimelineAssetRef, TimelineMessagePart},
        turn::ResponseSegment,
    };
    let png = include_bytes!("../../../../assets/avatars/crazy.png");
    let asset = |mime: &str, size: u64| TimelineAssetRef {
        digest: format!("{:064x}", size),
        size,
        media_type: mime.into(),
    };
    let kind = i % 8;
    let mut m = message(
        100 + i as u128,
        match kind {
            2 => MessageRole::Assistant,
            7 => MessageRole::System,
            _ => MessageRole::User,
        },
    );
    m.content = if kind == 1 {
        format!("Wrapped row {i}: ") + &"long mixed Unicode строка content ".repeat(12)
    } else {
        format!("mixed row {i}")
    };
    let raw = match kind {
        2 => {
            m.speaker = Some("crazy".into());
            serde_json::to_value(vec![
                ResponseSegment {
                    text: m.content.clone(),
                    emotions: vec!["joy".into()],
                    ..Default::default()
                },
                ResponseSegment {
                    text: "second segment".into(),
                    ..Default::default()
                },
            ])
            .unwrap()
        }
        3 => serde_json::to_value(vec![TimelineMessagePart::Image {
            asset: asset("image/png", png.len() as u64),
        }])
        .unwrap(),
        4 => serde_json::to_value(vec![TimelineMessagePart::File {
            asset: asset("application/octet-stream", 1024),
        }])
        .unwrap(),
        5 => serde_json::to_value(vec![TimelineMessagePart::Audio {
            asset: asset("audio/wav", 4096),
        }])
        .unwrap(),
        _ => serde_json::Value::String(m.content.clone()),
    };
    m.fields.insert("content".into(), raw);
    m
}

// A frozen mixed-history workload. Synthetic immutable Presenter publications
// use distinct anchors for edits; image commands traverse the actual UI ingress.
fn mixed_history_workload(count: usize, viewport: (f32, f32), scale: f32) {
    use neuromita::{settings::StructuredDisplayMode, timeline::MessageHistory};
    let (mut state, mut commands) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    let mut settings = crate::desktop::settings_state::fixture();
    Arc::make_mut(&mut settings)
        .values
        .interface
        .chat_presentation
        .show_system_messages = true;
    Arc::make_mut(&mut settings)
        .values
        .interface
        .structured_display = StructuredDisplayMode::Brief;
    state.settings = Some(settings);
    state.selection = Some(ChatSelection {
        character: CharacterId::Crazy,
        revision: 1,
    });
    state.navigate(Page::Sandbox);
    let origin = state.origin().unwrap();
    let mut rt = Runtime::new(state, crate::desktop::view, viewport, Env::new(true, scale));
    rt.add_font(include_bytes!("../../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice());
    let png = include_bytes!("../../../../assets/avatars/crazy.png");
    let make = mixed_history_message;
    let history: Vec<_> = (0..count).map(make).collect();
    let key = |i: usize| uuid::Uuid::from_u128(100 + i as u128).to_string();
    let target_index = (count / 2 / 8) * 8;
    let target = key(target_index);
    let mut current = request(
        1,
        origin.character,
        TurnIntent::Initiate,
        RequestState::Processing(ProcessingStage::GeneratingText),
    );
    rt.update_if(|s, tx| {
        s.apply_rendered(
            Update::Snapshot(
                origin,
                snapshot(1, count as u64, vec![current.clone()], history),
            ),
            tx,
        )
    });
    rt.frame(0.016);
    rt.settle_all();
    frame(&mut rt);
    let mut max_mounted = 0;
    let mut max_cached = 0;
    let mut max_ready = 0;
    let mut requests = 0;
    let mut clock = 0.0;
    let mut step = |rt: &mut Runtime<State>, n: usize| {
        for _ in 0..n {
            while let Ok(command) = commands.try_recv() {
                if let Command::ReadMessageImage(o, _, _, _, ticket) = command {
                    assert_eq!(o, origin);
                    requests += 1;
                    rt.update_if(|s, tx| {
                        s.apply_rendered(Update::MessageImage(o, ticket, Ok(png.to_vec())), tx)
                    });
                }
            }
            clock += 0.016;
            rt.update_if(|s, tx| s.poll_resources(clock, tx));
            rt.frame(0.016);
            let (cached, ready, pending) =
                rt.state.sandbox_ui.messages.thumbnails.resource_counts();
            assert!(cached <= 24 && pending <= 1);
            max_cached = max_cached.max(cached);
            max_ready = max_ready.max(ready);
            let mounted = rt
                .elements()
                .iter()
                .filter(|e| {
                    !e.exiting
                        && e.key
                            .as_ref()
                            .is_some_and(|k| uuid::Uuid::parse_str(k).is_ok())
                })
                .count();
            assert!(mounted < 250, "unbounded mounted rows: {mounted}");
            max_mounted = max_mounted.max(mounted);
            if pending > 0 {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
    };
    step(&mut rt, 24);
    assert_eq!(rt.state.chat.conversation().history().len(true), count);
    assert!(rt.state.sandbox_ui.chat_at_bottom);
    rt.update(|_, tx| tx.scroll_center_in_instant("chat-scroll", &target));
    step(&mut rt, 24);
    assert!(!rt.state.sandbox_ui.chat_at_bottom);
    let before = rt.presented(&target).expect("detached target").0[1];
    let stable = |rt: &Runtime<State>| {
        let after = rt.presented(&target).expect("reader target").0[1];
        assert!(
            (before - after).abs() < 2.0,
            "reader anchor {before} -> {after}"
        );
    };
    let original = rt
        .state
        .chat
        .conversation()
        .snapshot()
        .unwrap()
        .messages
        .clone();
    let publish =
        |rt: &mut Runtime<State>, messages: Arc<MessageHistory>, request: &RequestView| {
            let old = rt.state.chat.conversation().snapshot().unwrap();
            let mut next = request_tick(old, old.requests.revision + 1, vec![request.clone()]);
            next.at.through += 1;
            next.actionable_messages = Arc::new(messages.iter().map(|m| m.event_id).collect());
            next.messages = messages;
            rt.update_if(|s, tx| s.apply_rendered(Update::Snapshot(origin, next), tx));
        };
    let mut appended = (*original).clone();
    appended.push(Arc::new(make(count)));
    let appended = Arc::new(appended);
    publish(&mut rt, appended.clone(), &current);
    step(&mut rt, 16);
    stable(&rt);
    let mut removed = (*appended).clone();
    removed.remove(1);
    publish(&mut rt, Arc::new(removed), &current);
    step(&mut rt, 16);
    stable(&rt);
    let edited = Arc::new(
        appended
            .iter()
            .enumerate()
            .map(|(i, m)| {
                if i != target_index {
                    return m.clone();
                }
                let mut m = m.as_ref().clone();
                m.content = "edited row".into();
                m.fields
                    .insert("content".into(), serde_json::json!(m.content));
                Arc::new(m)
            })
            .collect::<MessageHistory>(),
    );
    publish(&mut rt, edited.clone(), &current);
    step(&mut rt, 16);
    stable(&rt);
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("edited row"))
    );
    let base = rt.stats.rebuilds;
    let regions = rt.retained_stats().splices;
    let fallbacks = rt.retained_stats().fallbacks;
    let mut value = String::new();
    for i in 0..40 {
        value.push_str(if i % 2 == 0 {
            " текст"
        } else {
            " content"
        });
        stream_tick(&mut rt, origin, &mut current, &value, false);
        stable(&rt);
        assert_eq!(
            rt.state.chat.conversation().streaming_content().unwrap().1,
            value
        );
        assert_eq!(
            text(&rt, "sandbox-streamed-label").as_deref(),
            Some(value.as_str())
        );
    }
    let delta = (
        rt.stats.rebuilds - base,
        rt.retained_stats().splices - regions,
        rt.retained_stats().fallbacks - fallbacks,
    );
    assert_eq!(
        rt.state.chat.conversation().streaming_content().unwrap().1,
        value
    );
    rt.update(|s, _| {
        Arc::make_mut(s.settings.as_mut().unwrap())
            .values
            .interface
            .chat_presentation
            .show_system_messages = false
    });
    step(&mut rt, 16);
    assert_eq!(
        rt.state.chat.conversation().history().len(false),
        count + 1 - count / 8
    );
    assert!(rt.presented(&target).is_some());
    rt.update(|_, tx| tx.scroll_to_bottom_instant("chat-scroll"));
    step(&mut rt, 24);
    assert!(rt.state.sandbox_ui.chat_at_bottom);
    assert_eq!(
        text(&rt, "sandbox-streamed-label").as_deref(),
        Some(value.as_str())
    );
    let mut bottom = (*edited).clone();
    bottom.push(Arc::new(make(count + 1)));
    publish(&mut rt, Arc::new(bottom), &current);
    step(&mut rt, 24);
    assert!(rt.state.sandbox_ui.chat_at_bottom);
    assert!(rt.presented(&key(count + 1)).is_some());
    let mount = rt.state.sandbox_ui.stream_region.mount_token().unwrap();
    rt.update(|s, _| s.navigate(Page::Home));
    rt.frame(0.016);
    rt.settle_all();
    frame(&mut rt);
    assert!(!mount.invalidate());
    let hidden = rt.stats.rebuilds;
    stream_tick(&mut rt, origin, &mut current, "latest while hidden", false);
    assert_eq!(rt.stats.rebuilds, hidden);
    assert_eq!(
        rt.state.chat.conversation().streaming_content().unwrap().1,
        "latest while hidden"
    );
    rt.update(|s, _| s.navigate(Page::Sandbox));
    rt.frame(0.016);
    rt.settle_all();
    step(&mut rt, 24);
    assert_eq!(
        text(&rt, "sandbox-streamed-label").as_deref(),
        Some("latest while hidden")
    );
    let request = Arc::make_mut(&mut current.snapshot);
    request.revision += 1;
    request.durable_resolution = Some(DurableRequestResolution::AcceptedElsewhere(EventId::new()));
    let next = request_tick(
        rt.state.chat.conversation().snapshot().unwrap(),
        request.revision,
        vec![current.clone()],
    );
    rt.update_if(|s, tx| s.apply_rendered(Update::Snapshot(origin, next), tx));
    step(&mut rt, 16);
    assert!(rt.state.chat.conversation().active_request().is_none());
    assert!(rt.find("sandbox-streamed-label").is_none());
    let mut branch = snapshot(
        1000,
        8,
        vec![],
        (0..8).map(|i| make(count + 10 + i)).collect(),
    );
    branch.at.branch_id = uuid::Uuid::from_u128(99999);
    branch.selection = TimelineSelection {
        branch_id: BranchId(branch.at.branch_id),
        generation: 2,
    };
    rt.update_if(|s, tx| s.apply_rendered(Update::Snapshot(origin, branch), tx));
    step(&mut rt, 24);
    assert_eq!(rt.state.chat.conversation().history().len(true), 8);
    assert!(
        rt.state
            .chat
            .conversation()
            .history()
            .message_index(EventId(uuid::Uuid::from_u128(100 + target_index as u128)))
            .is_none()
    );
    assert!(rt.find("sandbox-streamed-label").is_none());
    rt.update(|s, _| s.navigate(Page::Home));
    frame(&mut rt);
    assert_eq!(
        rt.state.sandbox_ui.messages.thumbnails.resource_counts(),
        (0, 0, 0)
    );
    drop(step);
    assert!(
        requests > 0 && max_cached > 0 && max_ready > 0,
        "image workload did not decode"
    );
    println!(
        "MIXED count={count} scale={scale} max_mounted={max_mounted} max_cached={max_cached} max_ready={max_ready} image_requests={requests} reader_y={before} stream_root_splice_fallback={delta:?} paint_mismatches={}",
        rt.paint_keep_mismatches()
    );
}

#[test]
fn sandbox_mixed_50_dpi100() {
    mixed_history_workload(50, (1440.0, 900.0), 1.0);
}
#[test]
fn sandbox_mixed_50_dpi125() {
    mixed_history_workload(50, (1120.0, 680.0), 1.25);
}
#[test]
fn sandbox_mixed_1000_dpi100() {
    mixed_history_workload(1000, (1440.0, 900.0), 1.0);
}
#[test]
fn sandbox_mixed_1000_dpi125() {
    mixed_history_workload(1000, (1120.0, 680.0), 1.25);
}
#[test]
fn sandbox_mixed_10000_dpi100() {
    mixed_history_workload(10000, (1440.0, 900.0), 1.0);
}
#[test]
fn sandbox_mixed_10000_dpi125() {
    mixed_history_workload(10000, (1120.0, 680.0), 1.25);
}

/// The diagnostic compares two independently constructed fresh-paint runtimes
/// before attributing any difference to release-like PaintKeep copies.
#[derive(Debug)]
struct MixedPaintSample {
    offset: (f64, f64),
    resources: (usize, usize, usize),
    verifier: usize,
    instances: Vec<rune::render::Instance>,
    raster_digest: Option<[u8; 32]>,
}

fn mixed_raster_digest(rt: &mut Runtime<State>, px: [u32; 2]) -> Option<[u8; 32]> {
    let instances = rt.instances().to_vec();
    match crate::desktop::paint_probe::raster(rt, &instances, px) {
        Ok(pixels) => Some(
            ring::digest::digest(&ring::digest::SHA256, &pixels)
                .as_ref()
                .try_into()
                .unwrap(),
        ),
        Err(reason) => {
            println!("MIXED_COPY CPU raster unavailable: {reason:?}");
            None
        }
    }
}

fn mixed_copy_trace(
    count: usize,
    viewport: (f32, f32),
    scale: f32,
    copies: bool,
) -> Vec<MixedPaintSample> {
    use neuromita::settings::StructuredDisplayMode;
    let (mut state, mut commands) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    let mut settings = crate::desktop::settings_state::fixture();
    Arc::make_mut(&mut settings)
        .values
        .interface
        .chat_presentation
        .show_system_messages = true;
    Arc::make_mut(&mut settings)
        .values
        .interface
        .structured_display = StructuredDisplayMode::Brief;
    state.settings = Some(settings);
    state.selection = Some(ChatSelection {
        character: CharacterId::Crazy,
        revision: 1,
    });
    state.navigate(Page::Sandbox);
    let origin = state.origin().unwrap();
    let mut rt = Runtime::new(state, crate::desktop::view, viewport, Env::new(true, scale));
    rt.set_paint_keep_strict(false);
    rt.set_paint_keep_copies(copies);
    rt.set_wheel_glide(false);
    rt.add_font(include_bytes!("../../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice());
    let history = (0..count).map(mixed_history_message).collect();
    let current = request(
        1,
        origin.character,
        TurnIntent::Initiate,
        RequestState::Processing(ProcessingStage::GeneratingText),
    );
    rt.update_if(|s, tx| {
        s.apply_rendered(
            Update::Snapshot(origin, snapshot(1, count as u64, vec![current], history)),
            tx,
        )
    });
    rt.frame(0.016);
    rt.settle_all();
    frame(&mut rt);
    let png = include_bytes!("../../../../assets/avatars/crazy.png");
    let mut clock = 0.0;
    let mut step = |rt: &mut Runtime<State>| {
        while let Ok(command) = commands.try_recv() {
            if let Command::ReadMessageImage(o, _, _, _, ticket) = command {
                assert_eq!(o, origin);
                rt.update_if(|s, tx| {
                    s.apply_rendered(Update::MessageImage(o, ticket, Ok(png.to_vec())), tx)
                });
                // Only the diagnostic synchronizes decode completion before sampling.
                rt.state
                    .sandbox_ui
                    .messages
                    .thumbnails
                    .wait_cached_decodes();
            }
        }
        clock += 0.016;
        rt.update_if(|s, tx| s.poll_resources(clock, tx));
        rt.frame(0.016);
    };
    for _ in 0..24 {
        step(&mut rt);
    }
    let target = uuid::Uuid::from_u128(100 + (count / 2 / 8 * 8 + 3) as u128).to_string();
    rt.update(|_, tx| tx.scroll_center_in_instant("chat-scroll", &target));
    for _ in 0..24 {
        step(&mut rt);
    }
    assert!(!rt.state.sandbox_ui.chat_at_bottom);
    let (x, y) = rt.find("chat-scroll").expect("chat scrollport");
    let start = rt.scroll_offset_f64("chat-scroll").unwrap();
    let px = [(viewport.0 * scale) as u32, (viewport.1 * scale) as u32];
    let mut trace = Vec::new();
    for delta in [-32.0, -32.0, -32.0, -32.0, 32.0, 32.0, 32.0, 32.0]
        .into_iter()
        .cycle()
        .take(32)
    {
        rt.wheel(x, y, delta);
        for subframe in 0..4 {
            step(&mut rt);
            let resources = rt.state.sandbox_ui.messages.thumbnails.resource_counts();
            assert!(resources.0 <= 24 && resources.2 <= 1);
            // Every frame is compared at instance level; only the last frame of each
            // wheel step is rasterized. A GPU-only scene is reported as unavailable.
            let raster_digest = (subframe == 3)
                .then(|| mixed_raster_digest(&mut rt, px))
                .flatten();
            trace.push(MixedPaintSample {
                offset: rt.scroll_offset_f64("chat-scroll").unwrap(),
                resources,
                verifier: rt.paint_keep_mismatches(),
                instances: rt.instances().to_vec(),
                raster_digest,
            });
        }
    }
    assert!(
        trace.iter().any(|sample| sample.offset != start),
        "scroll never moved"
    );
    assert!(
        trace.iter().any(|sample| sample.resources.1 > 0),
        "no decoded image exercised"
    );
    trace
}

#[derive(Default, Debug)]
struct MixedPaintDiff {
    count: bool,
    geometry: usize,
    over_limit: usize,
    other: usize,
    max_geometry: f64,
    fields: std::collections::BTreeMap<(&'static str, usize), usize>,
}
impl MixedPaintDiff {
    fn exact(&self) -> bool {
        !self.count && self.geometry == 0 && self.other == 0
    }
}
fn mixed_paint_diff(a: &[rune::render::Instance], b: &[rune::render::Instance]) -> MixedPaintDiff {
    let mut diff = MixedPaintDiff {
        count: a.len() != b.len(),
        ..Default::default()
    };
    if diff.count {
        return diff;
    }
    for (a, b) in a.iter().zip(b) {
        let triangle = a.params[1] == rune::render::KIND_TRIANGLE
            && b.params[1] == rune::render::KIND_TRIANGLE;
        for (field, aa, bb) in [
            ("rect", a.rect, b.rect),
            ("radii", a.radii, b.radii),
            ("fill", a.fill, b.fill),
            ("border", a.border, b.border),
            ("params", a.params, b.params),
            ("uv", a.uv, b.uv),
            ("clip", a.clip, b.clip),
        ] {
            for i in 0..4 {
                if aa[i].to_bits() == bb[i].to_bits() {
                    continue;
                }
                *diff.fields.entry((field, i)).or_default() += 1;
                let delta = (f64::from(aa[i]) - f64::from(bb[i])).abs();
                // This is a vertical-scroll diagnostic classification, not a
                // replacement for the axis-aware Rune comparator.
                if triangle
                    && delta.is_finite()
                    && match field {
                        "rect" | "radii" => i == 1 || i == 3,
                        "uv" => i == 1,
                        _ => false,
                    }
                {
                    diff.geometry += 1;
                    diff.max_geometry = diff.max_geometry.max(delta);
                    diff.over_limit += usize::from(delta > 0.00005);
                } else {
                    diff.other += 1;
                }
            }
        }
        for i in 0..4 {
            if a.fade[i] != b.fade[i] {
                diff.other += 1;
                *diff.fields.entry(("fade", i)).or_default() += 1;
            }
        }
    }
    diff
}

fn mixed_copy_diagnostic(count: usize, viewport: (f32, f32), scale: f32) {
    let a = mixed_copy_trace(count, viewport, scale, false);
    let b = mixed_copy_trace(count, viewport, scale, false);
    let c = mixed_copy_trace(count, viewport, scale, true);
    assert_eq!(a.len(), b.len());
    assert_eq!(a.len(), c.len());
    let mut control_instances = 0;
    let mut control_raster = 0;
    let mut control_state_diff = 0;
    let mut copy_state_diff = 0;
    let mut raster_available = 0;
    let mut comparable = 0;
    let mut copy_instances = 0;
    let mut raster_comparable = 0;
    let mut copy_raster = 0;
    let mut max_geometry = 0.0_f64;
    let mut over_limit = 0;
    let mut other = 0;
    let mut count_mismatch = 0;
    for (frame, ((a, b), c)) in a.iter().zip(&b).zip(&c).enumerate() {
        let control = mixed_paint_diff(&a.instances, &b.instances);
        let same_control_state = a.offset == b.offset && a.resources == b.resources;
        control_state_diff += usize::from(!same_control_state);
        copy_state_diff += usize::from(a.offset != c.offset || a.resources != c.resources);
        if same_control_state && control.exact() {
            control_instances += 1;
        }
        if same_control_state
            && control.exact()
            && a.offset == c.offset
            && a.resources == c.resources
        {
            comparable += 1;
            let diff = mixed_paint_diff(&a.instances, &c.instances);
            if !diff.exact() {
                copy_instances += 1;
                count_mismatch += usize::from(diff.count);
                max_geometry = max_geometry.max(diff.max_geometry);
                over_limit += diff.over_limit;
                other += diff.other;
                println!(
                    "MIXED_COPY rows={count} scale={scale} frame={frame} verifier={} diff={diff:?}",
                    a.verifier
                );
            }
        }
        if let (Some(a_pixels), Some(b_pixels), Some(c_pixels)) =
            (a.raster_digest, b.raster_digest, c.raster_digest)
        {
            raster_available += 1;
            if same_control_state && a_pixels == b_pixels {
                control_raster += 1;
                if a.offset == c.offset && a.resources == c.resources {
                    raster_comparable += 1;
                    copy_raster += usize::from(a_pixels != c_pixels);
                }
            }
        }
    }
    println!(
        "MIXED_COPY_SUMMARY rows={count} scale={scale} frames={} verifier_a={} verifier_b={} control_state_diff={control_state_diff} copy_state_diff={copy_state_diff} control_instances={control_instances} comparable={comparable} copy_instances={copy_instances} count_mismatch={count_mismatch} max_geometry={max_geometry:.12} over_limit={over_limit} other={other} raster_available={raster_available}/32 control_raster={control_raster} raster_comparable={raster_comparable} copy_raster={copy_raster}",
        a.len(),
        a.last().unwrap().verifier,
        b.last().unwrap().verifier
    );
    assert!(
        comparable > 0 || raster_comparable > 0,
        "independent ordinary control was inconclusive on every sampled frame"
    );
}

#[test]
fn mixed_paint_diff_classifies_ulp_and_exact_fields() {
    let a = rune::render::Instance {
        rect: [0.0, 512.0, 1.0, 1.0],
        radii: [0.0; 4],
        fill: [0.0; 4],
        border: [0.0; 4],
        params: [0.0, rune::render::KIND_TRIANGLE, 0.0, 1.0],
        uv: [0.0; 4],
        clip: [0.0; 4],
        fade: [0; 4],
    };
    assert!(mixed_paint_diff(&[a], &[a]).exact());
    assert!(mixed_paint_diff(&[a], &[]).count);
    let mut b = a;
    b.rect[1] = f32::from_bits(512.0_f32.to_bits() + 1);
    let d = mixed_paint_diff(&[a], &[b]);
    assert_eq!((d.geometry, d.over_limit, d.other), (1, 1, 0));
    assert_eq!(d.max_geometry, 0.00006103515625);
    b.fill[0] = 1.0;
    b.fade[3] = 1;
    let d = mixed_paint_diff(&[a], &[b]);
    assert_eq!((d.geometry, d.over_limit, d.other), (1, 1, 2));
}

#[test]
#[ignore = "diagnostic only: actual-copy differences and independent-renderer control"]
fn sandbox_mixed_copy_50_dpi100() {
    mixed_copy_diagnostic(50, (1440.0, 900.0), 1.0);
}
#[test]
#[ignore = "diagnostic only: actual-copy differences and independent-renderer control"]
fn sandbox_mixed_copy_50_dpi125() {
    mixed_copy_diagnostic(50, (1120.0, 680.0), 1.25);
}
#[test]
#[ignore = "diagnostic only: actual-copy differences and independent-renderer control"]
fn sandbox_mixed_copy_1000_dpi100() {
    mixed_copy_diagnostic(1000, (1440.0, 900.0), 1.0);
}
#[test]
#[ignore = "diagnostic only: actual-copy differences and independent-renderer control"]
fn sandbox_mixed_copy_1000_dpi125() {
    mixed_copy_diagnostic(1000, (1120.0, 680.0), 1.25);
}
#[test]
#[ignore = "diagnostic only: actual-copy differences and independent-renderer control"]
fn sandbox_mixed_copy_10000_dpi100() {
    mixed_copy_diagnostic(10000, (1440.0, 900.0), 1.0);
}
#[test]
#[ignore = "diagnostic only: actual-copy differences and independent-renderer control"]
fn sandbox_mixed_copy_10000_dpi125() {
    mixed_copy_diagnostic(10000, (1120.0, 680.0), 1.25);
}

#[test]
fn rune_reactivity_chat_receipts_preserve_hidden_draft_and_shared_error() {
    use crate::desktop_common::contracts::ChatSubmission;
    let (mut state, mut commands) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    state.settings = Some(crate::desktop::settings_state::fixture());
    state.selection = Some(ChatSelection {
        character: CharacterId::Crazy,
        revision: 1,
    });
    state.navigate(Page::Sandbox);
    let origin = state.origin().unwrap();
    assert!(state.apply(Update::Snapshot(origin, snapshot(1, 0, vec![], vec![]))));
    let mut rt = Runtime::new(
        state,
        crate::desktop::view,
        (1440.0, 900.0),
        Env::new(true, 1.0),
    );
    rt.add_font(include_bytes!("../../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice());
    rt.settle_all();
    frame(&mut rt);
    let publish = |rt: &mut Runtime<State>, ticket, o, result| {
        rt.update_if(|s, tx| s.apply_rendered(Update::ChatReceipt(ticket, o, result), tx));
        frame(rt);
    };
    let mut submit = |rt: &mut Runtime<State>, draft: &str, hidden: bool| {
        rt.update(|s, _| {
            s.navigate(Page::Sandbox);
            s.chat.composer_mut().editor_mut().replace_text(draft);
            s.submit_message();
            if hidden {
                s.navigate(Page::Home);
            }
        });
        rt.settle_all();
        frame(rt);
        let Command::SubmitChat(ticket, o, ChatSubmission::Text(text)) =
            commands.try_recv().unwrap()
        else {
            panic!("expected text submit")
        };
        assert_eq!(o, origin);
        assert_eq!(text, draft);
        assert!(rt.state.chat.operations().message_pending());
        ticket
    };
    let ticket = submit(&mut rt, "hidden send", true);
    let before = rt.stats.rebuilds;
    publish(
        &mut rt,
        uuid::Uuid::new_v4(),
        origin,
        Err("foreign send".into()),
    );
    publish(
        &mut rt,
        ticket,
        ChatOrigin {
            selection_revision: 0,
            ..origin
        },
        Ok(()),
    );
    assert_eq!(rt.stats.rebuilds, before);
    assert!(rt.state.chat.operations().message_pending());
    publish(&mut rt, ticket, origin, Ok(()));
    assert_eq!(rt.stats.rebuilds, before);
    assert!(!rt.state.chat.operations().message_pending());
    assert!(rt.state.chat.composer().editor().text.is_empty());
    publish(&mut rt, ticket, origin, Err("duplicate send".into()));
    assert_eq!(rt.stats.rebuilds, before);
    assert!(rt.state.error.is_none());
    let ticket = submit(&mut rt, "visible send", false);
    let before = rt.stats.rebuilds;
    publish(&mut rt, ticket, origin, Ok(()));
    assert!(rt.stats.rebuilds > before);
    assert!(!rt.state.chat.operations().message_pending());
    assert!(rt.state.chat.composer().editor().text.is_empty());
    let ticket = submit(&mut rt, "retained after rejection", true);
    let before = rt.stats.rebuilds;
    publish(&mut rt, ticket, origin, Err("current send error".into()));
    assert!(rt.stats.rebuilds > before);
    assert_eq!(rt.state.error.as_deref(), Some("current send error"));
    assert_eq!(
        rt.state.chat.composer().editor().text,
        "retained after rejection"
    );
    assert!(!rt.state.chat.operations().message_pending());
    let before = rt.stats.rebuilds;
    publish(&mut rt, ticket, origin, Ok(()));
    assert_eq!(rt.stats.rebuilds, before);
    rt.update(|s, _| s.navigate(Page::Sandbox));
    rt.settle_all();
    frame(&mut rt);
    assert_eq!(
        rt.state.chat.composer().editor().text,
        "retained after rejection"
    );
}

#[test]
fn message_menu_and_editor_sessions_reject_same_event_aba_and_retry_callbacks() {
    use crate::desktop::sandbox_messages::{MessageMenuIntent, MessageScope};
    use neuromita::presentation::ConversationChange;
    let (mut state, mut commands) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    state.settings = Some(crate::desktop::settings_state::fixture());
    state.selection = Some(ChatSelection {
        character: CharacterId::Crazy,
        revision: 1,
    });
    state.navigate(Page::Sandbox);
    let origin = state.origin().unwrap();
    let mut user = message(900, MessageRole::User);
    user.fields
        .insert("content".into(), serde_json::json!(user.content));
    let id = user.event_id;
    assert!(state.apply(Update::Snapshot(
        origin,
        snapshot(1, 900, vec![], vec![user.clone()])
    )));
    let scope = MessageScope::new(&state, state.chat().conversation().snapshot().unwrap());
    let point = rune::PointerPress { x: 10.0, y: 20.0 };
    state.message_menu_open(scope, id, 0, point, "wrong text", true);
    assert!(state.message_menu_read().is_none());
    state.message_menu_open(scope, id, 0, point, &user.content, true);
    let first = state.message_menu_read().unwrap().binding;
    state.message_menu_intent(first, MessageMenuIntent::Close);
    state.message_menu_open(scope, id, 0, point, &user.content, true);
    let second = state.message_menu_read().unwrap().binding;
    assert_ne!(first.dialog.ticket, second.dialog.ticket);
    state.message_menu_intent(first, MessageMenuIntent::Close);
    assert!(
        state
            .message_menu_intent(first, MessageMenuIntent::Copy(user.content.clone()))
            .is_none()
    );
    state.message_menu_intent(first, MessageMenuIntent::Hide);
    assert_eq!(
        state.message_menu_read().unwrap().binding.dialog.ticket,
        second.dialog.ticket
    );
    assert!(commands.try_recv().is_err());
    state.message_menu_intent(second, MessageMenuIntent::Edit);
    let first_edit = state.message_edit_read().unwrap().binding;
    state.message_edit_close(first_edit);
    state.message_menu_open(scope, id, 0, point, &user.content, true);
    state.message_menu_intent(
        state.message_menu_read().unwrap().binding,
        MessageMenuIntent::Edit,
    );
    let editor = state.message_edit_read().unwrap().binding;
    assert_ne!(first_edit.ticket, editor.ticket);
    assert!(state.message_edit_at(first_edit).is_none());
    state.message_edit_close(first_edit);
    state
        .message_edit_at(editor)
        .unwrap()
        .replace_text("revision");
    state.message_edit_save(editor, "stale draft");
    assert!(commands.try_recv().is_err());
    state.message_edit_save(editor, "revision");
    let Command::PreviewAt(ticket, who, fence, operation) = commands.try_recv().unwrap() else {
        panic!("revision preview")
    };
    assert_eq!(who, origin);
    assert!(
        matches!(&operation,ConversationChange::ReviseMessage(event,text) if *event==id && text=="revision")
    );
    assert!(state.message_edit_read().is_none());
    assert!(state.apply(Update::ChangePreviewReceipt(
        ticket,
        origin,
        Ok((operation.clone(), 1))
    )));
    state.sandbox_decide_change(false);
    assert!(matches!(commands.try_recv().unwrap(),Command::DecideChangeAt(t,_,false) if t==ticket));
    assert!(state.apply(Update::ChangeDecisionReceipt(ticket, origin, Ok(()))));
    let retry = state.message_edit_read().unwrap().binding;
    assert_eq!(retry.ticket, ticket);
    assert!(state.message_edit_at(editor).is_none());
    state.message_edit_save(editor, "revision");
    assert!(commands.try_recv().is_err());
    assert_eq!(state.message_edit_read().unwrap().text.text, "revision");
    state.message_edit_save(retry, "revision");
    let Command::PreviewAt(next, _, next_fence, operation) = commands.try_recv().unwrap() else {
        panic!("retry preview")
    };
    assert_ne!(next, ticket);
    assert_eq!(next_fence, fence);
    assert!(state.apply(Update::ChangePreviewReceipt(
        next,
        origin,
        Ok((operation, 1))
    )));
    state.sandbox_decide_change(true);
    assert!(matches!(commands.try_recv().unwrap(),Command::DecideChangeAt(t,_,true) if t==next));
    assert!(!state.apply(Update::ChangeDecisionReceipt(ticket, origin, Ok(()))));
    assert!(state.apply(Update::ChangeDecisionReceipt(next, origin, Ok(()))));
    assert!(state.message_edit_read().is_none());
}

#[test]
fn message_image_and_series_callbacks_admit_only_current_publications() {
    use crate::desktop::{features::chat::media::image_keys, sandbox_messages::MessageScope};
    use neuromita::timeline::domain::{TimelineAssetRef, TimelineMessagePart};
    let (mut state, mut commands) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    state.settings = Some(crate::desktop::settings_state::fixture());
    state.selection = Some(ChatSelection {
        character: CharacterId::Crazy,
        revision: 1,
    });
    state.navigate(Page::Sandbox);
    let origin = state.origin().unwrap();
    let mut user = message(901, MessageRole::User);
    let assets = ["a", "b"].map(|s| TimelineAssetRef {
        digest: s.repeat(64),
        size: 1,
        media_type: "image/png".into(),
    });
    user.fields.insert(
        "content".into(),
        serde_json::to_value(
            assets
                .into_iter()
                .map(|asset| TimelineMessagePart::Image { asset })
                .collect::<Vec<_>>(),
        )
        .unwrap(),
    );
    let id = user.event_id;
    let keys = image_keys(&user);
    assert!(state.apply(Update::Snapshot(
        origin,
        snapshot(1, 901, vec![], vec![user])
    )));
    let scope = MessageScope::new(&state, state.chat().conversation().snapshot().unwrap());
    let closed = state.message_expansion(id, true);
    assert!(state.message_series_toggle(scope, id, &keys, closed));
    let first = state.message_expansion(id, true);
    assert!(state.message_image_open(scope, &keys[0], Some(first)));
    let Command::ReadMessageImage(_, _, _, _, first_image) = commands.try_recv().unwrap() else {
        panic!("image read")
    };
    let first_binding = state.message_image_read().unwrap().binding;
    assert_eq!(first_image, first_binding.ticket);
    state.message_image_close(first_binding);
    assert!(state.message_series_toggle(scope, id, &keys, first));
    assert!(state.message_series_toggle(scope, id, &keys, state.message_expansion(id, true)));
    let second = state.message_expansion(id, true);
    assert!(!state.message_series_toggle(scope, id, &keys, first));
    assert!(!state.message_image_open(scope, &keys[0], Some(first)));
    state.message_tile_visibility(scope, keys[0].clone(), Some(first), true);
    assert!(commands.try_recv().is_err());
    assert!(state.message_image_open(scope, &keys[0], Some(second)));
    let Command::ReadMessageImage(_, _, _, _, second_image) = commands.try_recv().unwrap() else {
        panic!("second image read")
    };
    state.message_image_close(first_binding);
    assert_eq!(
        state.message_image_read().unwrap().binding.ticket,
        second_image
    );
    assert!(!state.sandbox_image_result(first_image, Err("stale".into())));
    assert!(state.sandbox_image_result(second_image, Err("current".into())));
    assert!(!state.sandbox_image_result(second_image, Err("duplicate".into())));
    assert!(matches!(state.message_image_read().unwrap().result,Some(Err(e)) if e=="current"));
    state.message_tile_visibility(scope, keys[0].clone(), Some(second), true);
    let Command::ReadMessageImage(_, _, _, _, pending) = commands.try_recv().unwrap() else {
        panic!("thumbnail read")
    };
    state.message_tile_visibility(scope, keys[0].clone(), Some(first), false);
    assert!(state.sandbox_image_result(pending, Err("current thumbnail".into())));
    assert!(
        matches!(state.sandbox_ui.messages.thumbnails.get(&keys[0]),Some(Err(e)) if e=="current thumbnail")
    );
}

#[test]
fn system_message_filter_retires_only_system_callbacks_and_previews() {
    use crate::desktop::{features::chat::media::image_keys, sandbox_messages::MessageScope};
    use neuromita::timeline::domain::{TimelineAssetRef, TimelineMessagePart};
    let (mut state, mut commands) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    state.settings = Some(crate::desktop::settings_state::fixture());
    Arc::make_mut(state.settings.as_mut().unwrap())
        .values
        .interface
        .chat_presentation
        .show_system_messages = true;
    state.selection = Some(ChatSelection {
        character: CharacterId::Crazy,
        revision: 1,
    });
    state.navigate(Page::Sandbox);
    let origin = state.origin().unwrap();
    let user = message(902, MessageRole::User);
    let user_id = user.event_id;
    let mut system = message(903, MessageRole::System);
    system.fields.insert(
        "content".into(),
        serde_json::to_value(vec![TimelineMessagePart::Image {
            asset: TimelineAssetRef {
                digest: "a".repeat(64),
                size: 1,
                media_type: "image/png".into(),
            },
        }])
        .unwrap(),
    );
    let system_id = system.event_id;
    let key = image_keys(&system).remove(0);
    assert!(state.apply(Update::Snapshot(
        origin,
        snapshot(1, 903, vec![], vec![user, system])
    )));
    let scope = MessageScope::new(&state, state.chat().conversation().snapshot().unwrap());
    assert!(state.message_image_open(scope, &key, None));
    assert!(matches!(
        commands.try_recv().unwrap(),
        Command::ReadMessageImage(..)
    ));
    state.message_tile_visibility(scope, key.clone(), None, true);
    let Command::ReadMessageImage(_, _, _, _, pending) = commands.try_recv().unwrap() else {
        panic!("thumbnail read")
    };
    let mut settings = state.settings.as_deref().unwrap().clone();
    let update = |settings: &neuromita::settings::SettingsSnapshot| {
        Update::Administration(Box::new(
            crate::desktop_common::contracts::AdministrationSnapshot {
                settings: Arc::new(settings.clone()),
                presets: neuromita::presentation::PresetsView {
                    assignments: Default::default(),
                    revision: 20,
                    records: vec![],
                    providers: vec![],
                    parameters: vec![],
                },
                prompt_sets: vec![],
            },
        ))
    };
    settings.revision += 1;
    settings
        .values
        .interface
        .chat_presentation
        .show_system_messages = false;
    state.apply(update(&settings));
    assert!(state.message_image_read().is_none());
    assert!(state.sandbox_image_result(pending, Err("hidden".into())));
    assert!(state.sandbox_ui.messages.thumbnails.get(&key).is_none());
    settings.revision += 1;
    settings
        .values
        .interface
        .chat_presentation
        .show_system_messages = true;
    state.apply(update(&settings));
    assert!(scope.message(&state, user_id).is_some());
    assert!(scope.message(&state, system_id).is_none());
    assert!(!state.message_image_open(scope, &key, None));
    assert!(state.message_image_read().is_none());
    let current = MessageScope::new(&state, state.chat().conversation().snapshot().unwrap());
    assert!(current.message(&state, system_id).is_some());
}
