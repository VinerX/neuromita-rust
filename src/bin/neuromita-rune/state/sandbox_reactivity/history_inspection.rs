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
    use crate::desktop::sandbox_diagnostics::Section;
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
    let mut next = snapshot(1, 7, vec![], vec![reply.clone()]);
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
    let binding = rt.state.message_menu_read().unwrap().binding;
    rt.update(|s, _| {
        s.message_menu_intent(
            binding,
            MessageMenuIntent::Diagnostics(expected, Section::Retrieval),
        );
    });
    assert!(
        matches!(commands.try_recv().unwrap(),Command::DiagnosticView(owner,_,Some(id)) if owner==origin && id==expected)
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
