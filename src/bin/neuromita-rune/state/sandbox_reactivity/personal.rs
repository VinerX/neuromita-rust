use super::*;
use crate::desktop_common::contracts::{PersonalAction, PersonalReceipt, PersonalTicket};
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
    assert_eq!(ticket.character, character);
    ticket
}

fn receipt(ticket: PersonalTicket, admitted: bool) -> Update {
    let mut history = snapshot(1, 2, vec![], vec![message(2, MessageRole::Assistant)]);
    history.character = ticket.character;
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
        let (mut s, mut rx) = fixture(false);
        s.choose_history(s.navigation_epoch(), true);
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
            s.personal.picker = true;
            s.personal_choose(epoch, CharacterId::Kind);
            s.personal.picker = true;
            s.personal_choose(s.navigation_epoch(), CharacterId::Crazy);
        } else {
            s.choose_history(epoch, false);
            s.choose_history(s.navigation_epoch(), true);
        }
        assert!(visible.is_cancelled());
    }
}

#[test]
fn personal_switch_in_flight_preserves_both_editors_and_unity_scope() {
    let (mut s, mut rx) = fixture(false);
    let origin = s.origin();
    let unity = s.chat_surface_stamp();
    s.choose_history(s.navigation_epoch(), true);
    let first = read(&mut rx, CharacterId::Crazy);
    assert!(s.apply(receipt(first, false)));
    assert!(s.chat_editor_at(unity).is_none());
    s.submit_current();
    let epoch = s.navigation_epoch();
    let reply = send(&mut s, &mut rx);
    s.personal.picker = true;
    s.personal_choose(epoch, CharacterId::Kind);
    let other = read(&mut rx, CharacterId::Kind);
    assert!(s.apply(receipt(other, false)));
    assert!(s.personal_editor(epoch).is_none());
    s.personal_editor(s.navigation_epoch())
        .unwrap()
        .replace_text("second");
    s.choose_history(s.navigation_epoch(), false);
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
    s.choose_history(s.navigation_epoch(), true);
    assert_eq!(s.personal.current().unwrap().1.editor.text, "second");
    let reload = read(&mut rx, CharacterId::Kind);
    assert!(!s.apply(receipt(other, true)));
    assert!(s.apply(receipt(reload, false)));
    s.personal.picker = true;
    s.personal_choose(s.navigation_epoch(), CharacterId::Crazy);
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
    s.choose_history(s.navigation_epoch(), true);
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
    click(&mut rt, "history-personal");
    let ticket = read(&mut rx, CharacterId::Crazy);
    let mut question = message(10, MessageRole::User);
    question.content = "Мита, что будем делать вечером?".into();
    let mut answer = message(11, MessageRole::Assistant);
    answer.kind = EventKind::CharacterMessage;
    answer.speaker = Some(ticket.character.to_string());
    answer.content = "Давай испечём печенье и выберем фильм. Ты за комедию или детектив?".into();
    let history = snapshot(1, 11, vec![], vec![question, answer]);
    rt.update_if(|s, tx| {
        s.apply_rendered(
            Update::Personal(PersonalReceipt {
                ticket,
                history: Ok(history),
                admitted: false,
                failure: None,
            }),
            tx,
        )
    });
    frame(&mut rt);
    assert!(text(&rt, "history-live-mode").unwrap().contains("Hardcore"));
    let origin = rt.state.origin().unwrap();
    let mut game = request_tick(
        rt.state.chat().conversation().snapshot().unwrap(),
        2,
        vec![],
    );
    game.hardcore = false;
    rt.update_if(|s, tx| s.apply_rendered(Update::Snapshot(origin, game), tx));
    frame(&mut rt);
    assert!(!text(&rt, "history-live-mode").unwrap().contains("Hardcore"));
    let mut game = request_tick(
        rt.state.chat().conversation().snapshot().unwrap(),
        3,
        vec![],
    );
    game.hardcore = true;
    rt.update_if(|s, tx| s.apply_rendered(Update::Snapshot(origin, game), tx));
    frame(&mut rt);
    assert!(text(&rt, "history-live-mode").unwrap().contains("Hardcore"));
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
    click(&mut rt, "personal-character-option-Kind");
    let other = read(&mut rx, CharacterId::Kind);
    rt.update_if(|s, tx| s.apply_rendered(receipt(other, false), tx));
    frame(&mut rt);
    assert_eq!(rt.state.personal.current().unwrap().0, CharacterId::Kind);
    assert_eq!(rt.state.selection.unwrap().character, CharacterId::Crazy);
    click(&mut rt, "history-unity");
    assert!(rt.state.game_history_read_only());
    assert!(rt.find("chat-input").is_none());
    assert!(rx.try_recv().is_err());
}

#[test]
fn personal_rejection_preserves_draft_and_read_failure_never_enables_send() {
    let (mut s, mut rx) = fixture(true);
    s.choose_history(s.navigation_epoch(), true);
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
