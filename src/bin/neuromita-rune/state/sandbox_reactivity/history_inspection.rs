use super::*;
use crate::desktop::{
    features::chat::ChangeKind,
    sandbox_messages::{MessageMenuIntent, MessageScope},
    timeline_record,
};

#[test]
fn permission_change_rebuilds_and_stale_preview_can_only_be_cancelled() {
    let (mut s, mut commands) = State::fixture_with_command_channel();
    s.connection = Connection::Connected("fixture".into());
    s.settings = Some(crate::desktop::settings_state::fixture());
    s.selection = Some(ChatSelection {
        character: CharacterId::Crazy,
        revision: 1,
    });
    s.navigate(Page::Sandbox);
    let origin = s.origin().unwrap();
    let first = snapshot(1, 1, vec![], vec![message(1, MessageRole::User)]);
    let mut locked = request_tick(&first, 2, vec![]);
    locked.read_only = true;
    s.observe_conversation(origin, first).unwrap();
    while commands.try_recv().is_ok() {}
    s.sandbox_change(ChangeKind::Reset);
    let Command::PreviewAt(ticket, _, _, operation) = commands.try_recv().unwrap() else {
        panic!("expected preview")
    };
    assert!(s.apply(Update::ChangePreviewReceipt(
        ticket,
        origin,
        Ok((operation, 1))
    )));
    let flow = s.chat_change_read().unwrap().flow;
    assert!(s.can_confirm_change(flow));
    let observation = s.observe_conversation(origin, locked).unwrap();
    assert!(observation.changed && !observation.stream_text_only && !observation.timeline_changed);
    assert!(!s.can_confirm_change(flow));
    s.sandbox_decide_change(true);
    assert!(commands.try_recv().is_err());
    let mut other = snapshot(3, 1, vec![], vec![message(1, MessageRole::User)]);
    other.selection.generation += 1;
    s.observe_conversation(origin, other).unwrap();
    assert!(s.sandbox_live());
    s.sandbox_decide_change(true);
    assert!(commands.try_recv().is_err());
    s.sandbox_decide_change(false);
    assert!(
        matches!(commands.try_recv().unwrap(),Command::DecideChangeAt(id,_,false) if id==ticket)
    );
}

#[test]
fn record_inspection_is_local_scoped_and_available_for_read_only_history() {
    let (mut s, mut commands) = State::fixture_with_command_channel();
    s.connection = Connection::Connected("fixture".into());
    s.settings = Some(crate::desktop::settings_state::fixture());
    s.selection = Some(ChatSelection {
        character: CharacterId::Crazy,
        revision: 1,
    });
    s.navigate(Page::Sandbox);
    let origin = s.origin().unwrap();
    let mut reply = message(7, MessageRole::Assistant);
    reply.diagnostic_request_id = Some(RequestId(uuid::Uuid::from_u128(123)));
    let id = reply.event_id;
    let mut next = snapshot(1, 7, vec![], vec![reply.clone()]);
    next.read_only = true;
    s.observe_conversation(origin, next).unwrap();
    while commands.try_recv().is_ok() {}
    let scope = MessageScope::new(&s, s.chat().conversation().snapshot().unwrap());
    s.message_menu_open(
        scope,
        id,
        0,
        rune::PointerPress { x: 10.0, y: 20.0 },
        &reply.content,
        true,
    );
    let read = s.message_menu_read().unwrap();
    assert!(!read.can_edit && !read.can_hide);
    assert_eq!(read.diagnostic_request, reply.diagnostic_request_id);
    s.message_menu_intent(read.binding, MessageMenuIntent::Hide);
    s.message_menu_intent(read.binding, MessageMenuIntent::Record);
    assert_eq!(s.message_record_read().unwrap().2.event_id, id);
    assert!(s.message_menu_read().is_none());
    assert!(commands.try_recv().is_err());
    s.set_hidden_chat_through(Some(7));
    s.sandbox_diagnostics();
    assert!(s.sandbox_ui.diagnostics.ready());
    assert!(commands.try_recv().is_err());
    assert!(s.message_record_read().is_none());
    s.message_menu_intent(read.binding, MessageMenuIntent::Record);
    assert!(s.message_record_read().is_none());
}

#[test]
fn read_only_reply_menu_renders_inspection_actions_and_routes_the_diagnostic_id() {
    let (mut s, mut commands) = State::fixture_with_command_channel();
    s.connection = Connection::Connected("fixture".into());
    s.settings = Some(crate::desktop::settings_state::fixture());
    s.selection = Some(ChatSelection {
        character: CharacterId::Crazy,
        revision: 1,
    });
    s.navigate(Page::Sandbox);
    let origin = s.origin().unwrap();
    let mut reply = message(7, MessageRole::Assistant);
    reply.kind = EventKind::CharacterMessage;
    reply.speaker = Some(CharacterId::Crazy.to_string());
    let expected = RequestId(uuid::Uuid::from_u128(42));
    reply.request_id = Some(RequestId(uuid::Uuid::from_u128(41)));
    reply.diagnostic_request_id = Some(expected);
    let mut latest = message(8, MessageRole::Assistant);
    latest.kind = EventKind::CharacterMessage;
    latest.speaker = reply.speaker.clone();
    latest.request_id = Some(RequestId(uuid::Uuid::from_u128(43)));
    let mut next = snapshot(1, 8, vec![], vec![reply.clone(), latest]);
    next.read_only = true;
    s.observe_conversation(origin, next).unwrap();
    let mut rt = Runtime::new(
        s,
        crate::desktop::view,
        (1440.0, 900.0),
        Env::new(true, 1.0),
    );
    frame(&mut rt);
    let (x, y) = rt
        .find(&format!("sandbox-bubble-{}-0", reply.event_id.0))
        .unwrap();
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    frame(&mut rt);
    for key in [
        "sandbox-message-record",
        "sandbox-message-context",
        "sandbox-message-response",
        "sandbox-message-usage",
        "sandbox-message-retrieval",
    ] {
        assert!(rt.find(key).is_some(), "{key}");
    }
    assert!(rt.find("sandbox-message-edit").is_none());
    assert!(rt.find("sandbox-message-delete").is_none());
    while commands.try_recv().is_ok() {}
    let (x, y) = rt.find("sandbox-message-retrieval").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    frame(&mut rt);
    assert!(
        matches!(commands.try_recv().unwrap(),Command::DiagnosticView(owner,_,Some(id)) if owner==origin && id.request==expected)
    );
}

#[test]
fn page_filter_matches_full_fields_and_ids_without_changing_content() {
    let mut m = message(15, MessageRole::Assistant);
    m.fields.insert(
        "nested".into(),
        serde_json::json!({"value":format!("{}КОНЕЦ","я".repeat(8192))}),
    );
    m.request_id = Some(RequestId(uuid::Uuid::from_u128(42)));
    let original = m.clone();
    for q in [
        "конец",
        "nested",
        "assistant",
        &m.event_id.0.to_string(),
        &m.request_id.unwrap().0.to_string(),
    ] {
        assert!(timeline_record::matches(&m, q));
    }
    assert!(!timeline_record::matches(&m, "unknown"));
    assert_eq!(m, original);
    let relation = format!("request_id={}", m.request_id.unwrap().0);
    assert!(timeline_record::matches(&m, &relation));
    m.content = relation.clone();
    m.request_id = None;
    assert!(!timeline_record::matches(&m, &relation));
}

#[test]
fn history_actions_require_an_authorized_selection_even_at_the_same_anchor() {
    use crate::desktop::settings_state::Tab;
    use neuromita::settings::SettingsArea;
    let (mut s, mut commands) = State::fixture_with_command_channel();
    s.connection = Connection::Connected("fixture".into());
    s.settings = Some(crate::desktop::settings_state::fixture());
    s.selection = Some(ChatSelection {
        character: CharacterId::Crazy,
        revision: 1,
    });
    s.navigate(Page::Settings);
    s.select_settings_tab(Tab::Section(SettingsArea::Characters));
    s.set_settings_section_open("characters-history", true);
    s.character_history(0, true);
    let (ticket, character) = std::iter::from_fn(|| commands.try_recv().ok())
        .find_map(|command| match command {
            Command::ReadCharacterHistory(ticket, character, ..) => Some((ticket, character)),
            _ => None,
        })
        .unwrap();
    let origin = s.origin().unwrap();
    let current = snapshot(1, 1, vec![], vec![]);
    let page = neuromita::presentation::ConversationHistoryPage {
        character,
        at: current.at,
        selection: current.selection,
        offset: 0,
        total: 1,
        messages: vec![message(1, MessageRole::User)],
    };
    assert!(
        s.characters_ui
            .history_result(ticket, character, Ok(Box::new(page)))
    );
    s.observe_conversation(origin, current).unwrap();
    assert!(s.history_writable());
    let mut locked = snapshot(2, 1, vec![], vec![]);
    locked.read_only = true;
    s.observe_conversation(origin, locked).unwrap();
    assert!(!s.history_writable());
    let mut other = snapshot(3, 1, vec![], vec![]);
    other.selection.generation += 1;
    s.observe_conversation(origin, other).unwrap();
    assert!(!s.history_writable());
}

#[test]
fn detail_mode_retires_selection_and_preserves_only_read_operations() {
    use crate::desktop::features::history::{HistoryEditor, HistoryRequest};
    let mut m = message(1, MessageRole::User);
    m.fields
        .insert("content".into(), serde_json::json!(m.content));
    let id = m.event_id;
    let snap = snapshot(1, 1, vec![], vec![]);
    let mut h = HistoryEditor::new(snap.character);
    h.record_request(HistoryRequest::Read(1, None, 0), Ok(()));
    assert!(h.read_result(
        1,
        snap.character,
        Ok(Box::new(neuromita::presentation::ConversationHistoryPage {
            character: snap.character,
            at: snap.at,
            selection: snap.selection,
            offset: 0,
            total: 1,
            messages: vec![m]
        }))
    ));
    h.select(id);
    assert!(h.can_revise());
    let before = h.epoch();
    h.toggle_details();
    assert_ne!(before, h.epoch());
    assert!(!h.selected(id));
    h.select(id);
    assert!(h.selected(id));
    assert!(h.content_mut(h.epoch()).is_none());
    assert!(h.hide_intent().is_none() && h.clear_intent().is_none());
    assert!(h.begin_export().is_some());
    h.toggle_details();
    assert!(!h.selected(id));
    assert!(h.clear_intent().is_some());
}

#[test]
fn archived_reply_is_delivered_only_to_the_same_open_message_and_history() {
    use neuromita::settings::StructuredDisplayMode;
    let (mut s, mut commands) = State::fixture_with_command_channel();
    s.connection = Connection::Connected("fixture".into());
    let mut settings = crate::desktop::settings_state::fixture();
    Arc::get_mut(&mut settings)
        .unwrap()
        .values
        .interface
        .structured_display = StructuredDisplayMode::Json;
    s.settings = Some(settings);
    s.selection = Some(ChatSelection {
        character: CharacterId::Crazy,
        revision: 1,
    });
    s.navigate(Page::Sandbox);
    let origin = s.origin().unwrap();
    let mut reply = message(7, MessageRole::Assistant);
    let event = reply.event_id;
    let request = RequestId(uuid::Uuid::from_u128(42));
    reply.diagnostic_request_id = Some(request);
    reply.request_id = Some(RequestId(uuid::Uuid::from_u128(41)));
    s.observe_conversation(origin, snapshot(1, 7, vec![], vec![reply.clone()]))
        .unwrap();
    s.sandbox_ui.messages.set_structured_default(false);
    while commands.try_recv().is_ok() {}
    let scope = MessageScope::new(&s, s.chat().conversation().snapshot().unwrap());
    let toggle = |s: &mut State| {
        let binding = s.message_expansion(event, false);
        assert!(s.message_structured_toggle(scope, event, StructuredDisplayMode::Json, binding));
    };
    let mut ticket = || {
        let Command::ReadReplyText(ticket, _, id, actual, false) = commands.try_recv().unwrap()
        else {
            panic!("expected archive read")
        };
        assert_eq!((id, actual), (event, request));
        ticket
    };
    toggle(&mut s);
    let old = ticket();
    // A visibility notification for the already opened default/explicit row is idempotent.
    s.load_message_reply(
        scope,
        event,
        Some(request),
        s.message_expansion(event, false),
    );
    toggle(&mut s);
    toggle(&mut s);
    let current = ticket();
    assert_ne!(old, current);
    assert!(!s.apply(Update::ReplyText(old, event, Some("late".into()))));
    assert!(s.apply(Update::ReplyText(current, event, Some("current".into()))));
    assert_eq!(
        s.message_reply(&reply)
            .unwrap()
            .result
            .as_ref()
            .unwrap()
            .as_deref(),
        Some("current")
    );
    toggle(&mut s);
    toggle(&mut s);
    let pending = ticket();
    let mut other = snapshot(2, 7, vec![], vec![reply.clone()]);
    other.selection.generation += 1;
    s.observe_conversation(origin, other).unwrap();
    assert!(!s.apply(Update::ReplyText(
        pending,
        event,
        Some("previous history".into())
    )));
    assert!(s.message_reply(&reply).is_none());
}

#[test]
fn filtered_request_never_falls_back_to_another_actor() {
    let (mut s, mut commands) = State::fixture_with_command_channel();
    s.connection = Connection::Connected("fixture".into());
    s.selection = Some(ChatSelection {
        character: CharacterId::Crazy,
        revision: 1,
    });
    s.navigate(Page::Sandbox);
    let origin = s.origin().unwrap();
    let mut reply = message(7, MessageRole::Assistant);
    reply.speaker = Some(CharacterId::Kind.to_string());
    let id = RequestId(uuid::Uuid::new_v4());
    reply.request_id = Some(id);
    let mut next = snapshot(1, 7, vec![], vec![reply]);
    next.read_only = true;
    next.hardcore = true;
    s.observe_conversation(origin, next).unwrap();
    s.sandbox_ui.set_all_mitas_history(false);
    while commands.try_recv().is_ok() {}
    s.sandbox_diagnostics();
    assert!(s.sandbox_ui.diagnostics.ready());
    assert!(s.sandbox_ui.diagnostics.view().is_none());
    assert!(commands.try_recv().is_err());
    s.sandbox_ui.set_all_mitas_history(true);
    assert!(!s.sandbox_ui.diagnostics.open);
    s.sandbox_diagnostics();
    let Command::DiagnosticView(_, ticket, Some(target)) = commands.try_recv().unwrap() else {
        panic!("missing visible request")
    };
    assert_eq!(target.request, id);
    s.sandbox_ui.set_all_mitas_history(false);
    assert!(!s.apply(Update::DiagnosticView(origin, ticket, None)));
}

#[test]
fn diagnostic_target_requires_the_displayed_assistant_and_exact_request() {
    use crate::desktop_common::contracts::DiagnosticReply;
    let id = RequestId(uuid::Uuid::from_u128(42));
    let mut reply = message(7, MessageRole::Assistant);
    reply.request_id = Some(id);
    let unknown = snapshot(1, 7, vec![], vec![reply.clone()]);
    assert!(DiagnosticReply::from_history(&unknown, id, true, |_| true).is_none());
    reply.speaker = Some(CharacterId::Kind.to_string());
    let visible = snapshot(2, 7, vec![], vec![reply.clone()]);
    assert!(DiagnosticReply::from_history(&visible, id, true, |_| false).is_none());
    let target = DiagnosticReply::from_history(&visible, id, true, |_| true).unwrap();
    assert_eq!(target.author, CharacterId::Kind);
    assert_eq!(target.live_selection, Some(visible.selection));
    assert!(
        DiagnosticReply::from_history(&visible, RequestId(uuid::Uuid::from_u128(43)), true, |_| {
            true
        })
        .is_none()
    );
    reply.role = MessageRole::User;
    let replaced = snapshot(3, 7, vec![], vec![reply]);
    assert!(DiagnosticReply::from_history(&replaced, id, true, |_| true).is_none());
}
