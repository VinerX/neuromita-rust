//! Widget input and dispatch tests. No host, file-backed session, socket or provider.
use super::*;
use crate::desktop::{api_state::Field, settings_state::Tab};
use crate::desktop_common::contracts::{ChatSubmission, PresetEditorAction};
use neuromita::{generation::PresetRecord, presentation::PresetsPresenter, settings::SettingsArea};

fn render(state: State) -> Runtime<State> {
    let mut rt = Runtime::new(
        state,
        crate::desktop::view,
        (1120.0, 680.0),
        Env::new(true, 1.0),
    );
    rt.add_font(
        include_bytes!("../../../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
    );
    settle(&mut rt);
    rt
}

fn settle(rt: &mut Runtime<State>) {
    rt.frame(0.016);
    rt.settle_all();
    rt.frame(0.016);
}

fn capture(rt: &mut Runtime<State>, name: &str) {
    if std::env::var_os("NEUROMITA_TEST_CAPTURE_DIR").is_some() {
        super::super::api_acceptance::Screenshots::new().capture(rt, name);
        rt.set_viewport((1120.0, 680.0), 1.0);
        settle(rt);
    }
}

fn press(rt: &mut Runtime<State>, key: &'static str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
    assert!(
        (0.0..1120.0).contains(&x) && (0.0..680.0).contains(&y),
        "{key} at {x},{y}"
    );
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

fn reveal_and_press(rt: &mut Runtime<State>, key: &'static str) {
    rt.update(|_, tx| tx.scroll_into_view(key));
    settle(rt);
    press(rt, key);
}

fn type_chars(rt: &mut Runtime<State>, value: &str) {
    for ch in value.chars() {
        rt.key(rune::KeyEvent {
            key: rune::Key::Text(ch.to_string()),
            mods: Default::default(),
        });
        settle(rt);
    }
}

#[test]
fn manual_typing_switch_probe_cancel_and_save_by_pointer() {
    let (mut s, mut commands) = State::fixture_with_command_channel();
    s.connection = Connection::Connected("fixture".into());
    s.settings = Some(crate::desktop::settings_state::fixture());
    let mut catalog = crate::desktop::api_state::fixture();
    let row = &mut catalog.records[0];
    let id = row.id;
    row.configured = false;
    row.template_id = "";
    row.provider = "";
    row.model.clear();
    row.endpoint.clear();
    row.parameters = None;
    row.transforms.clear();
    row.api_key = None;
    s.api_ui.observe(catalog);
    s.navigate(Page::Settings);
    s.select_settings_tab(Tab::Section(SettingsArea::Api));
    let mut rt = render(s);
    assert!(!rt.state.api_ui.dirty());
    let url = "https://example.invalid/v1/chat/completions";
    reveal_and_press(&mut rt, "api-url");
    type_chars(&mut rt, url);
    assert_eq!(rt.state.api_ui.field(Field::Endpoint).text, url);
    assert!(!rt.state.api_workspace_read().can_save());
    reveal_and_press(&mut rt, "api-model");
    type_chars(&mut rt, "demo-1");
    assert_eq!(rt.state.api_ui.field(Field::Model).text, "demo-1");
    for (option, expected) in [
        ("api-provider-option-compatible", "compatible"),
        ("api-provider-option-none", PresetsPresenter::MANUAL_ID),
    ] {
        reveal_and_press(&mut rt, "api-provider-trigger");
        reveal_and_press(&mut rt, option);
        assert_eq!(rt.state.api_workspace_read().template, expected);
        assert_eq!(rt.state.api_ui.field(Field::Endpoint).text, url);
        assert_eq!(rt.state.api_ui.field(Field::Model).text, "demo-1");
    }
    capture(&mut rt, "slot5301-manual");
    while commands.try_recv().is_ok() {}
    press(&mut rt, "api-check");
    let Ok(Command::CheckPreset(ticket, selected, probe)) = commands.try_recv() else {
        panic!("probe not dispatched");
    };
    assert_eq!(selected, id);
    assert_eq!(probe.protocol, PresetRecord::MANUAL_PROTOCOL);
    assert_eq!(probe.endpoint, url);
    press(&mut rt, "api-check-cancel");
    assert!(matches!(commands.try_recv(), Ok(Command::CancelPresetCheck(t)) if t == ticket));
    press(&mut rt, "api-save");
    let Ok(Command::PresetEditor(_, PresetEditorAction::Save(selected, _, edit))) =
        commands.try_recv()
    else {
        panic!("save not dispatched");
    };
    let connection = edit.connection.as_ref().unwrap();
    assert_eq!(selected, id);
    assert!(connection.manual);
    assert_eq!(connection.model, "demo-1");
    assert_eq!(connection.endpoint, url);
    assert!(commands.try_recv().is_err());
}

#[test]
fn journal_filters_without_losing_focus_and_opens_only_the_visible_failure() {
    let mut s = State::fixture();
    s.settings = Some(crate::desktop::settings_state::fixture());
    crate::desktop::preview_journal(&mut s);
    let mut rt = render(s);
    let rows = rt.state.logs_read().unwrap();
    assert!(rows.path.is_none());
    assert_eq!((rows.total, rows.shown, rows.issues), (4, 4, 3));
    let plain = rt.state.log_ui.copy_text();
    assert!(plain.contains("30.12.2026 00:59:52"));
    assert!(plain.contains("response_format"));
    assert!(!plain.contains("QA_HIDDEN") && !plain.contains("HTTP 200"));
    press(&mut rt, "logs-toggle");
    let technical = rt.state.log_ui.copy_text();
    assert!(technical.contains("ProviderResponseMalformed http_status=200"));
    assert!(!technical.contains("503") && !technical.contains("QA_HIDDEN"));
    press(&mut rt, "logs-search");
    for (digit, prefix) in [("4", "4"), ("0", "40"), ("0", "400")] {
        type_chars(&mut rt, digit);
        assert_eq!(rt.state.logs_read().unwrap().search.text, prefix);
    }
    assert_eq!(rt.state.logs_read().unwrap().shown, 1);
    type_chars(&mut rt, "9");
    assert_eq!(rt.state.logs_read().unwrap().shown, 0);
    assert!(rt.find("logs-inspect-http").is_none());
    press(&mut rt, "logs-reset");
    assert_eq!(rt.state.logs_read().unwrap().shown, 4);
    press(&mut rt, "logs-inspect-http");
    assert_eq!(rt.state.mount().page(), Some(Page::Sandbox));
    let dialog = &rt.state.sandbox_ui.diagnostics;
    assert!(dialog.open && dialog.ready() && dialog.view().is_none());
}

#[test]
fn stop_the_visible_game_attempt_then_send_a_single_digit() {
    for character in [CharacterId::Kind, CharacterId::Crazy] {
        let (mut s, mut commands) = State::fixture_with_command_channel();
        s.connection = Connection::Connected("fixture".into());
        s.settings = Some(crate::desktop::settings_state::fixture());
        s.selection = Some(ChatSelection {
            character: CharacterId::Crazy,
            revision: 1,
        });
        s.navigate(Page::Sandbox);
        let origin = s.origin().unwrap();
        let mut game = request(
            301,
            character,
            TurnIntent::Initiate,
            RequestState::Processing(ProcessingStage::GeneratingText),
        );
        let source = RequestSource::Game(uuid::Uuid::new_v4());
        game.metadata.source = source;
        Arc::make_mut(&mut game.snapshot).metadata = game.metadata.clone();
        let id = game.metadata.id;
        s.observe_conversation(origin, snapshot(1, 0, vec![game], vec![]))
            .unwrap();
        let mut rt = render(s);
        let other = character == CharacterId::Kind;
        assert_eq!(rt.presented("game-request-phase").is_some(), other);
        assert_eq!(rt.presented("game-request-stop").is_some(), other);
        assert_eq!(rt.presented("sandbox-request-status").is_some(), !other);
        capture(
            &mut rt,
            if other {
                "slot5301-other"
            } else {
                "slot5301-selected"
            },
        );
        while commands.try_recv().is_ok() {}
        press(
            &mut rt,
            if other {
                "game-request-stop"
            } else {
                "chat-send"
            },
        );
        assert!(matches!(commands.try_recv(), Ok(Command::Cancel(o, i, src))
            if (o, i, src) == (origin, id, source)));
        assert!(commands.try_recv().is_err());

        // Supply the next observed state explicitly. No worker consumes the command.
        let next = request_tick(rt.state.chat.conversation().snapshot().unwrap(), 2, vec![]);
        rt.update_if(|s, tx| s.apply_rendered(Update::Snapshot(origin, next), tx));
        settle(&mut rt);
        assert!(rt.presented("game-request-progress").is_none());
        assert!(rt.presented("sandbox-request-status").is_none());
        press(&mut rt, "chat-input");
        type_chars(&mut rt, "1");
        // The fixture has no worker. Typing queues EditDraft before the send click.
        let Ok(Command::EditDraft(o, ticket, text)) = commands.try_recv() else {
            panic!("{character:?}: expected EditDraft after typing");
        };
        assert_eq!(o, origin);
        assert_eq!(text, "1");
        assert!(rt.state.chat.composer().awaiting(ticket));
        assert!(commands.try_recv().is_err(), "{character:?}: early command");
        assert!(
            rt.state.submit_binding().is_some(),
            "{character:?}: send disabled"
        );
        press(&mut rt, "chat-send");
        assert!(
            rt.state.chat.operations().message_pending(),
            "{character:?}: send not dispatched"
        );
        assert!(
            matches!(commands.try_recv(), Ok(Command::SubmitChat(_, o, ChatSubmission::Text(v)))
            if o == origin && v == "1")
        );
        assert!(commands.try_recv().is_err());
    }
}

#[test]
fn read_only_stop_targets_only_the_visible_unity_attempt() {
    for (hardcore, read_only, all) in [
        (false, false, true),
        (false, true, false),
        (true, true, false),
        (true, true, true),
    ] {
        let (mut s, mut commands) = State::fixture_with_command_channel();
        s.connection = Connection::Connected("fixture".into());
        s.settings = Some(crate::desktop::settings_state::fixture());
        s.selection = Some(ChatSelection {
            character: CharacterId::Crazy,
            revision: 1,
        });
        s.navigate(Page::Sandbox);
        let origin = s.origin().unwrap();
        let source = RequestSource::Game(uuid::Uuid::new_v4());
        let attempt = |id, character, src| {
            let mut r = request(
                id,
                character,
                TurnIntent::Initiate,
                RequestState::Processing(ProcessingStage::GeneratingText),
            );
            r.metadata.source = src;
            Arc::make_mut(&mut r.snapshot).metadata = r.metadata.clone();
            r
        };
        let model = |rev, rows| {
            let mut next = snapshot(rev, 0, rows, vec![]);
            next.hardcore = hardcore;
            next.read_only = read_only;
            next
        };
        let selected = attempt(301, CharacterId::Crazy, source);
        let other = attempt(302, CharacterId::Kind, source);
        let (visible, hidden) = if all {
            (other.metadata.id, selected.metadata.id)
        } else {
            (selected.metadata.id, other.metadata.id)
        };
        s.observe_conversation(origin, model(1, vec![selected, other]))
            .unwrap();
        s.sandbox_ui.set_all_mitas_history(all);
        let mut rt = render(s);
        assert!(rt.presented("game-request-phase").is_some());
        assert!(rt.presented("game-request-stop").is_some());
        for key in ["chat-input", "chat-send", "chat-composer"] {
            assert!(rt.presented(key).is_none(), "{key}");
        }
        let scope = rt.state.chat_surface_stamp();
        assert!(!rt.state.chat_editor_current(scope));
        while commands.try_recv().is_ok() {}
        for intent in [
            RequestIntent::Retry(visible),
            RequestIntent::Cancel(hidden, source),
            RequestIntent::Cancel(visible, RequestSource::Presenter),
            RequestIntent::Cancel(visible, RequestSource::Game(uuid::Uuid::new_v4())),
        ] {
            rt.state.request_intent(scope, intent);
        }
        assert!(commands.try_recv().is_err());
        press(&mut rt, "game-request-stop");
        assert!(
            matches!(commands.try_recv(), Ok(Command::Cancel(o, id, src))
            if (o, id, src) == (origin, visible, source))
        );
        assert!(commands.try_recv().is_err());

        let replacement = attempt(303, CharacterId::Crazy, source);
        let next = model(2, vec![replacement]);
        rt.update_if(|s, tx| s.apply_rendered(Update::Snapshot(origin, next), tx));
        settle(&mut rt);
        assert_eq!(rt.state.live_game_progress().unwrap().id.0.as_u128(), 303);
        rt.state
            .request_intent(scope, RequestIntent::Cancel(visible, source));
        assert!(commands.try_recv().is_err());

        let follow = attempt(304, CharacterId::Crazy, RequestSource::GameFollowUp);
        let id = follow.metadata.id;
        let next = model(3, vec![follow]);
        rt.update_if(|s, tx| s.apply_rendered(Update::Snapshot(origin, next), tx));
        settle(&mut rt);
        assert!(rt.presented("game-request-phase").is_some());
        assert!(rt.presented("game-request-stop").is_none());
        let scope = rt.state.chat_surface_stamp();
        rt.state.request_intent(
            scope,
            RequestIntent::Cancel(id, RequestSource::GameFollowUp),
        );
        assert!(commands.try_recv().is_err());
    }
}
