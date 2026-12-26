use super::*;
use crate::desktop::sandbox_state::RosterIntent;
use crate::desktop_common::contracts::{PersonalAction, PersonalReceipt, PersonalTicket};
use neuromita::presentation::{ChatRoster, GroupConversation};
use tokio::sync::mpsc::Receiver;

fn fixture(hardcore: bool) -> (State, Receiver<Command>) {
    let (mut state, mut rx) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    state.settings = Some(crate::desktop::settings_state::fixture());
    state.selection = Some(ChatSelection {
        character: CharacterId::Crazy,
        revision: 1,
    });
    state.navigate(Page::Sandbox);
    let mut game = snapshot(1, 1, vec![], vec![message(1, MessageRole::User)]);
    game.read_only = hardcore;
    game.hardcore = hardcore;
    state.apply(Update::Snapshot(state.origin().unwrap(), game));
    state
        .chat
        .composer_mut()
        .editor_mut()
        .replace_text("unity draft");
    while rx.try_recv().is_ok() {}
    (state, rx)
}

fn read(rx: &mut Receiver<Command>, character: CharacterId) -> PersonalTicket {
    let Command::Personal(ticket, PersonalAction::Read) = rx.try_recv().unwrap() else {
        panic!("expected personal read")
    };
    assert_eq!(ticket.roster, ChatRoster::single(character));
    ticket
}

fn receipt(ticket: PersonalTicket, admitted: bool) -> Update {
    let mut history = snapshot(1, 2, vec![], vec![message(2, MessageRole::Assistant)]);
    history.character = ticket.roster.members().next().unwrap();
    history.group = ticket.roster.is_group().then_some(GroupConversation {
        roster: ticket.roster,
        turn: None,
    });
    Update::Personal(PersonalReceipt {
        ticket,
        history: Ok(history),
        failure: None,
        admitted,
    })
}

fn send(state: &mut State, rx: &mut Receiver<Command>) -> PersonalTicket {
    let epoch = state.navigation_epoch();
    state
        .personal_editor(epoch)
        .unwrap()
        .replace_text("private");
    state.personal_submit(epoch);
    state.personal_submit(epoch);
    let Command::Personal(ticket, PersonalAction::Reply(text, _)) = rx.try_recv().unwrap() else {
        panic!("expected personal reply")
    };
    assert_eq!(text, "private");
    assert!(rx.try_recv().is_err());
    ticket
}

#[test]
fn personal_playback_expires_on_switch_even_after_return() {
    for change_character in [false, true] {
        let (mut s, mut rx) = fixture(true);
        s.choose_history(s.navigation_epoch(), false);
        let initial = read(&mut rx, CharacterId::Crazy);
        assert!(s.apply(receipt(initial, false)));
        let epoch = s.navigation_epoch();
        s.personal_editor(epoch).unwrap().replace_text("private");
        s.personal_submit(epoch);
        let Command::Personal(_, PersonalAction::Reply(_, visible)) = rx.try_recv().unwrap() else {
            panic!("expected personal reply")
        };
        assert!(!visible.is_cancelled());
        if change_character {
            select(&mut s, epoch, CharacterId::Kind);
            let epoch = s.navigation_epoch();
            select(&mut s, epoch, CharacterId::Crazy);
        } else {
            s.choose_history(epoch, true);
            s.choose_history(s.navigation_epoch(), false);
        }
        assert!(visible.is_cancelled());
    }
}

#[test]
fn personal_switch_in_flight_preserves_both_editors_and_unity_scope() {
    let (mut s, mut rx) = fixture(true);
    let origin = s.origin();
    let unity = s.chat_surface_stamp();
    s.choose_history(s.navigation_epoch(), false);
    let first = read(&mut rx, CharacterId::Crazy);
    assert!(s.apply(receipt(first, false)));
    assert!(s.chat_editor_at(unity).is_none());
    s.submit_current();
    let epoch = s.navigation_epoch();
    let reply = send(&mut s, &mut rx);
    select(&mut s, epoch, CharacterId::Kind);
    let other = read(&mut rx, CharacterId::Kind);
    assert!(s.apply(receipt(other, false)));
    assert!(s.personal_editor(epoch).is_none());
    s.personal_editor(s.navigation_epoch())
        .unwrap()
        .replace_text("second");
    s.choose_history(s.navigation_epoch(), true);
    assert!(!s.apply(receipt(reply, true)));
    assert_eq!(s.origin(), origin);
    assert_eq!(s.chat().composer().editor().text, "unity draft");
    assert_eq!(
        s.chat().conversation().snapshot().unwrap().messages[0]
            .event_id
            .0
            .as_u128(),
        1
    );
    assert!(!s.chat_surface_current(unity));
    s.personal_submit(epoch);
    assert!(rx.try_recv().is_err());
    s.choose_history(s.navigation_epoch(), false);
    assert_eq!(s.personal.current().unwrap().1.editor.text, "second");
    let reload = read(&mut rx, CharacterId::Kind);
    assert!(!s.apply(receipt(other, true)));
    assert!(s.apply(receipt(reload, false)));
    let epoch = s.navigation_epoch();
    select(&mut s, epoch, CharacterId::Crazy);
    assert!(s.personal.current().unwrap().1.editor.text.is_empty());
    assert_eq!(
        s.personal
            .current()
            .unwrap()
            .1
            .history
            .as_ref()
            .unwrap()
            .messages[0]
            .event_id
            .0
            .as_u128(),
        2
    );
}

#[test]
fn personal_reconnect_reads_only_and_rejects_late_completion() {
    let (mut s, mut rx) = fixture(true);
    s.choose_history(s.navigation_epoch(), false);
    s.apply(receipt(read(&mut rx, CharacterId::Crazy), false));
    let ticket = send(&mut s, &mut rx);
    s.apply(Update::Stopped);
    assert!(s.personal.active);
    assert!(s.personal_editor(s.navigation_epoch()).is_none());
    s.apply(Update::Connected("fixture".into()));
    let refresh = read(&mut rx, CharacterId::Crazy);
    assert!(!s.apply(receipt(ticket, true)));
    assert!(s.apply(receipt(refresh, false)));
    let thread = s.personal.current().unwrap().1;
    assert!(thread.interrupted);
    assert_eq!(thread.editor.text, "private");
    assert!(rx.try_recv().is_err());
}

#[test]
fn personal_native_toggle_in_hardcore_has_no_game_actions() {
    let (state, mut rx) = fixture(true);
    let mut rt = Runtime::new(
        state,
        crate::desktop::view,
        (1120.0, 680.0),
        Env::new(true, 1.0),
    );
    rt.add_font(
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/fonts/fontawesome6-solid-6.7.2.ttf"
        ))
        .as_slice(),
    );
    frame(&mut rt);
    let click = |rt: &mut Runtime<State>, key: &str| {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.settle_all();
        frame(rt);
    };
    assert!(rt.find("chat-input").is_none());
    click(&mut rt, "sandbox-inspector-toggle");
    click(&mut rt, "history-sandbox");
    let ticket = read(&mut rx, CharacterId::Crazy);
    let mut question = message(10, MessageRole::User);
    question.content = "Мита, что будем делать вечером?".into();
    let mut answer = message(11, MessageRole::Assistant);
    answer.kind = EventKind::CharacterMessage;
    answer.speaker = Some(ticket.roster.members().next().unwrap().to_string());
    answer.content = "Давай испечём печенье и выберем фильм. Ты за комедию или детектив?".into();
    let history = snapshot(1, 11, vec![], vec![question, answer]);
    rt.update_if(|s, tx| {
        let redraw = s.apply_rendered(
            Update::Personal(PersonalReceipt {
                ticket,
                history: Ok(history),
                admitted: false,
                failure: None,
            }),
            tx,
        );
        assert!(
            redraw,
            "receiving the active history must invalidate the loading frame"
        );
        redraw
    });
    frame(&mut rt);
    rt.settle_all();
    frame(&mut rt);
    assert!(rt.elements().iter().any(|e| {
        !e.exiting
            && e.text
                .as_deref()
                .is_some_and(|text| text.contains("Давай испечём"))
    }));
    assert_eq!(rt.state.active_chat_mode(), "Hardcore");
    assert!(!rt.state.personal.viewing_hardcore());
    let origin = rt.state.origin().unwrap();
    let game = request_tick(
        rt.state.chat().conversation().snapshot().unwrap(),
        2,
        vec![],
    );
    assert!(rt.state.personal.active);
    rt.update_if(|s, tx| s.apply_rendered(Update::Snapshot(origin, game), tx));
    frame(&mut rt);
    assert!(rt.state.personal.active);
    let mut game = request_tick(
        rt.state.chat().conversation().snapshot().unwrap(),
        3,
        vec![],
    );
    game.read_only = false;
    game.hardcore = false;
    rt.update_if(|s, tx| s.apply_rendered(Update::Snapshot(origin, game), tx));
    frame(&mut rt);
    assert!(!rt.state.personal.viewing_hardcore());
    let mut game = request_tick(
        rt.state.chat().conversation().snapshot().unwrap(),
        4,
        vec![],
    );
    assert!(!rt.state.personal.active);
    assert!(rt.find("chat-input").is_some());
    game.read_only = true;
    game.hardcore = true;
    rt.update_if(|s, tx| s.apply_rendered(Update::Snapshot(origin, game), tx));
    frame(&mut rt);
    assert!(rt.state.personal.viewing_hardcore());
    assert!(!rt.state.personal.active);
    assert!(rt.find("personal-composer").is_none());
    click(&mut rt, "sandbox-inspector-toggle");
    click(&mut rt, "history-sandbox");
    let ticket = read(&mut rx, CharacterId::Crazy);
    rt.update_if(|s, tx| s.apply_rendered(receipt(ticket, false), tx));
    frame(&mut rt);
    assert!(rt.find("personal-composer").is_some());
    assert!(rt.find("sandbox-character-trigger").is_none());
    assert!(rt.find("sandbox-toggle-capture").is_none());
    rt.update(|s, _| {
        s.personal_editor(s.navigation_epoch())
            .unwrap()
            .replace_text("За детектив! А печенье с шоколадом?")
    });
    frame(&mut rt);
    super::super::api_acceptance::Screenshots::new().capture(&mut rt, "personal-hardcore");
    click(&mut rt, "personal-send");
    assert!(
        matches!(rx.try_recv(),Ok(Command::Personal(_,PersonalAction::Reply(value, _))) if value=="За детектив! А печенье с шоколадом?")
    );
    click(&mut rt, "personal-character-trigger");
    assert!(rt.find("personal-group-toggle").is_some());
    click(&mut rt, "personal-character-choice-item-Kind");
    let other = read(&mut rx, CharacterId::Kind);
    rt.update_if(|s, tx| s.apply_rendered(receipt(other, false), tx));
    frame(&mut rt);
    assert_eq!(
        rt.state.personal.current().unwrap().0,
        ChatRoster::single(CharacterId::Kind)
    );
    assert_eq!(rt.state.selection.unwrap().character, CharacterId::Crazy);
    assert!(rt.find("history-hardcore").is_none());
    click(&mut rt, "sandbox-inspector-toggle");
    assert_eq!(rt.state.inspector_character(), Some(CharacterId::Kind));
    assert!(std::ptr::eq(
        rt.state.inspector_snapshot().unwrap(),
        rt.state
            .personal
            .current()
            .unwrap()
            .1
            .history
            .as_deref()
            .unwrap()
    ));
    assert!(rt.find("sandbox-session-model").is_some());
    let old = rt.state.inspector_binding();
    click(&mut rt, "sandbox-inspector-actions");
    assert!(rt.find("sandbox-reset-character").is_none());
    assert!(rt.find("sandbox-refresh").is_some());
    rt.update(|s, _| {
        s.inspector_intent(
            old,
            crate::desktop::sandbox_state::InspectorIntent::HistoryMode(true),
        )
    });
    assert!(rt.state.personal.active);
    click(&mut rt, "sandbox-inspector-session");
    click(&mut rt, "history-hardcore");
    assert!(!rt.state.personal.active);
    assert!(rt.find("history-hardcore").is_none());
    assert!(rt.state.game_history_read_only());
    assert!(rt.find("chat-input").is_none());
    assert!(rx.try_recv().is_err());
}

#[test]
fn personal_rejection_preserves_draft_and_read_failure_never_enables_send() {
    let (mut s, mut rx) = fixture(true);
    s.choose_history(s.navigation_epoch(), false);
    let load = read(&mut rx, CharacterId::Crazy);
    s.apply(receipt(load, false));
    let ticket = send(&mut s, &mut rx);
    let Update::Personal(mut rejection) = receipt(ticket, false) else {
        unreachable!()
    };
    rejection.failure = Some("rejected".into());
    s.apply(Update::Personal(rejection));
    let (_, t) = s.personal.current().unwrap();
    assert_eq!(t.failure.as_deref(), Some("rejected"));
    assert_eq!(t.editor.text, "private");
    let epoch = s.navigation_epoch();
    s.personal_reload(epoch);
    let ticket = read(&mut rx, CharacterId::Crazy);
    s.apply(Update::Personal(PersonalReceipt {
        ticket,
        admitted: false,
        failure: None,
        history: Err("unavailable".into()),
    }));
    s.personal_submit(epoch);
    assert!(rx.try_recv().is_err());
    assert_eq!(s.personal.current().unwrap().1.editor.text, "private");
    s.personal_reload(epoch);
    let ticket = read(&mut rx, CharacterId::Crazy);
    s.apply(receipt(ticket, false));
    assert!(s.personal.current().unwrap().1.failure.is_none());
    assert!(rx.try_recv().is_err());
}

#[test]
fn saved_hardcore_is_read_only_until_live_mode_changes() {
    let (mut s, mut rx) = fixture(false);
    s.choose_history(s.navigation_epoch(), true);
    let Command::Personal(ticket, PersonalAction::ReadHardcore) = rx.try_recv().unwrap() else {
        panic!("expected saved Hardcore read");
    };
    let mut history = snapshot(1, 2, vec![], vec![message(2, MessageRole::Assistant)]);
    history.hardcore = true;
    history.read_only = true;
    assert!(s.apply(Update::Personal(PersonalReceipt {
        ticket,
        history: Ok(history),
        failure: None,
        admitted: false
    })));
    let epoch = s.navigation_epoch();
    assert!(
        s.personal
            .current()
            .unwrap()
            .1
            .history
            .as_ref()
            .unwrap()
            .hardcore
    );
    assert!(s.personal_editor(epoch).is_none());
    s.personal_submit(epoch);
    assert!(rx.try_recv().is_err());
    let origin = s.origin().unwrap();
    let refresh = request_tick(s.chat().conversation().snapshot().unwrap(), 2, vec![]);
    s.apply(Update::Snapshot(origin, refresh));
    assert!(s.personal_current(epoch));
    s.personal_reload(epoch);
    let Command::Personal(late, PersonalAction::ReadHardcore) = rx.try_recv().unwrap() else {
        panic!()
    };
    let mut game = request_tick(s.chat().conversation().snapshot().unwrap(), 3, vec![]);
    game.hardcore = true;
    game.read_only = true;
    s.apply(Update::Snapshot(origin, game));
    assert!(!s.personal.active);
    assert!(s.personal.viewing_hardcore());
    s.choose_history(epoch, false);
    assert!(!s.personal.active);
    s.choose_history(s.navigation_epoch(), false);
    let sandbox = read(&mut rx, CharacterId::Crazy);
    assert!(!s.apply(receipt(late, false)));
    assert!(s.apply(receipt(sandbox, false)));
    assert!(s.personal_editable(s.navigation_epoch()));
}

#[test]
fn missing_hardcore_run_shows_localized_empty_view_without_composer() {
    let (mut state, mut rx) = fixture(false);
    state.choose_history(state.navigation_epoch(), true);
    let Command::Personal(ticket, PersonalAction::ReadHardcore) = rx.try_recv().unwrap() else {
        panic!()
    };
    state.apply(Update::Personal(PersonalReceipt {
        ticket,
        admitted: false,
        failure: None,
        history: Err("no_hardcore_history".into()),
    }));
    let mut rt = Runtime::new(
        state,
        crate::desktop::view,
        (1120.0, 680.0),
        Env::new(true, 1.0),
    );
    rt.add_font(
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/fonts/fontawesome6-solid-6.7.2.ttf"
        ))
        .as_slice(),
    );
    frame(&mut rt);
    assert!(rt.find("history-no-hardcore").is_some());
    assert!(rt.find("personal-composer").is_none());
    assert!(rt.find("chat-input").is_none());
    assert!(rx.try_recv().is_err());
}

#[test]
fn launcher_roster_commits_from_current_picker_binding() {
    let (mut s, mut rx) = fixture(false);
    let origin = s.origin().unwrap();
    let roster = ChatRoster::new([CharacterId::Crazy, CharacterId::Kind]).unwrap();

    s.roster_intent(s.roster_binding(), RosterIntent::Toggle);
    s.roster_intent(s.roster_binding(), RosterIntent::Group(false));
    let stale = s.roster_binding();
    s.roster_intent(stale, RosterIntent::Member(CharacterId::Kind, false));
    s.roster_intent(stale, RosterIntent::Finish);
    assert!(rx.try_recv().is_err());

    s.roster_intent(s.roster_binding(), RosterIntent::Finish);
    assert!(!s.roster_read().0);
    let Command::SelectRoster(_, expected, selected) = rx.try_recv().unwrap() else {
        panic!("expected selection through the launcher presenter");
    };
    assert_eq!(expected, origin);
    assert_eq!(selected, roster);
    assert!(rx.try_recv().is_err());
    assert_eq!(s.origin(), Some(origin));
}

#[test]
fn hardcore_group_picker_and_send_keep_launcher_scope() {
    let (mut s, mut rx) = fixture(true);
    let origin = s.origin();
    s.roster_intent(s.roster_binding(), RosterIntent::Toggle);
    s.roster_intent(s.roster_binding(), RosterIntent::Group(false));
    assert!(s.roster_read().1.is_none());
    s.sandbox_select_roster(ChatRoster::new([CharacterId::Crazy, CharacterId::Kind]).unwrap());
    assert!(rx.try_recv().is_err());

    s.choose_history(s.navigation_epoch(), false);
    let solo = read(&mut rx, CharacterId::Crazy);
    assert!(s.apply(receipt(solo, false)));
    let epoch = s.navigation_epoch();
    intent(&mut s, epoch, RosterIntent::Toggle);
    intent(&mut s, epoch, RosterIntent::Group(false));
    let stale = s.personal.roster_menu.publication();
    intent(
        &mut s,
        epoch,
        RosterIntent::Member(CharacterId::Kind, false),
    );
    s.personal_roster_intent(epoch, stale, RosterIntent::Finish);
    assert!(rx.try_recv().is_err());
    intent(&mut s, epoch, RosterIntent::Finish);
    let Command::Personal(group, PersonalAction::Read) = rx.try_recv().unwrap() else {
        panic!("expected isolated roster history");
    };
    let roster = ChatRoster::new([CharacterId::Crazy, CharacterId::Kind]).unwrap();
    assert_eq!(group.roster, roster);
    let Update::Personal(mut wrong_roster) = receipt(group, false) else {
        unreachable!()
    };
    wrong_roster.history.as_mut().unwrap().group = None;
    assert!(!s.apply(Update::Personal(wrong_roster)));
    assert!(s.apply(receipt(group, false)));
    assert!(s.personal_editor(epoch).is_none());
    let reply = send(&mut s, &mut rx);
    assert_eq!(reply.roster, roster);
    s.choose_history(s.navigation_epoch(), true);
    assert!(!s.apply(receipt(reply, true)));
    assert!(s.game_history_read_only());
    assert_eq!(s.origin(), origin);
    assert_eq!(s.chat().composer().editor().text, "unity draft");
    assert!(rx.try_recv().is_err());
}

fn intent(s: &mut State, epoch: u64, intent: RosterIntent) {
    s.personal_roster_intent(epoch, s.personal.roster_menu.publication(), intent);
}

fn select(s: &mut State, epoch: u64, id: CharacterId) {
    intent(s, epoch, RosterIntent::Toggle);
    intent(s, epoch, RosterIntent::Select(id));
}

#[test]
fn sandbox_history_refresh_retires_diagnostics_only_when_the_reply_disappears() {
    let (mut s, mut rx) = fixture(true);
    s.choose_history(s.navigation_epoch(), false);
    let id = RequestId(uuid::Uuid::new_v4());
    let refresh = |rx: &mut Receiver<Command>, keep: bool| {
        let load = read(rx, CharacterId::Crazy);
        let mut reply = message(2, MessageRole::Assistant);
        reply.speaker = Some(CharacterId::Crazy.to_string());
        reply.diagnostic_request_id = Some(id);
        let mut rows = Vec::new();
        if keep {
            rows.push(reply);
        }
        rows.push(message(3, MessageRole::User));
        Update::Personal(PersonalReceipt {
            ticket: load,
            admitted: false,
            failure: None,
            history: Ok(snapshot(2, 3, vec![], rows)),
        })
    };
    assert!(s.apply(refresh(&mut rx, true)));
    let epoch = s.navigation_epoch();
    s.personal_diagnostics(epoch);
    let Command::DiagnosticView(owner, ticket, Some(_)) = rx.try_recv().unwrap() else {
        panic!("expected a scoped reply")
    };
    s.personal_reload(epoch);
    assert!(s.apply(refresh(&mut rx, true)));
    assert!(s.sandbox_ui.diagnostics.open);
    assert!(s.apply(Update::DiagnosticView(owner, ticket, None)));
    s.personal_reload(epoch);
    assert!(s.apply(refresh(&mut rx, false)));
    assert!(!s.sandbox_ui.diagnostics.open);
    s.personal_diagnostics(epoch);
    assert!(rx.try_recv().is_err());
}

#[test]
fn personal_diagnostics_only_accept_explicit_requests_in_the_displayed_history() {
    let (mut s, mut rx) = fixture(true);
    s.choose_history(s.navigation_epoch(), false);
    let load = read(&mut rx, CharacterId::Crazy);
    let epoch = s.navigation_epoch();
    s.personal_diagnostics(epoch);
    assert!(rx.try_recv().is_err());
    let Update::Personal(mut data) = receipt(load, false) else {
        unreachable!()
    };
    let id = neuromita::request::RequestId(uuid::Uuid::new_v4());
    let mut reply = message(2, MessageRole::Assistant);
    reply.speaker = Some(CharacterId::Crazy.to_string());
    reply.diagnostic_request_id = Some(id);
    data.history = Ok(snapshot(1, 2, vec![], vec![reply]));
    s.apply(Update::Personal(data));
    s.personal_diagnostics(epoch);
    let Command::DiagnosticView(owner, ticket, Some(request)) = rx.try_recv().unwrap() else {
        panic!("missing scoped request")
    };
    assert_eq!(request.request, id);
    assert!(request.live_selection.is_none());
    s.choose_history(epoch, true);
    assert!(!s.sandbox_ui.diagnostics.open);
    assert!(!s.apply(Update::DiagnosticView(owner, ticket, None)));
    s.personal_diagnostics(epoch);
    assert!(rx.try_recv().is_err());
}
