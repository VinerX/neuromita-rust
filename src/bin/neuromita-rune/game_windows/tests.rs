use super::*;
use crate::desktop::state::Connection;
use crate::desktop_common::contracts::{
    Command,
    game::{Action, Completion, Request, Scope},
};
use neuromita::{
    character::CharacterId,
    games::{GamePosition, UserGameCommand, chess::ChessDifficulty, seabattle::Orientation},
    presentation::{ChessAction, GameSnapshot},
    timeline::domain::BranchId,
};
use rune::{Env, Runtime};
use uuid::Uuid;

fn fixture() -> (State, tokio::sync::mpsc::Receiver<Command>) {
    let (mut state, commands) = State::fixture_with_command_channel();
    state.connection = Connection::Connected("fixture".into());
    state.settings = Some(crate::desktop::settings_state::fixture());
    seed_window(&mut state, Kind::Chess, CharacterId::Crazy);
    seed_window(&mut state, Kind::SeaBattle, CharacterId::Kind);
    Windows::attach_fixture(&mut state);
    (state, commands)
}
fn empty_snapshot() -> Arc<GameSnapshot> {
    Arc::new(GameSnapshot {
        position: GamePosition {
            branch: BranchId(Uuid::new_v4()),
            key: None,
            next_generation: 0,
            auto_reactions: false,
        },
        chess: None,
        sea_battle: None,
    })
}
fn seed_window(state: &mut State, kind: Kind, character: CharacterId) -> Scope {
    let scope = Scope {
        kind,
        character,
        binding: Uuid::new_v4(),
    };
    let ticket = Uuid::new_v4();
    state.games_ui.opened(
        scope,
        ticket,
        crate::desktop_common::contracts::game::WatchOwner::default(),
    );
    assert!(state.games_ui.complete(
        scope,
        ticket,
        Completion::Applied {
            snapshot: empty_snapshot(),
            warning: None
        }
    ));
    scope
}
fn chess_start() -> Intent {
    Intent::Chess(ChessAction::Start {
        player_white: true,
        difficulty: ChessDifficulty::Medium,
    })
}
fn sea_start() -> Intent {
    Intent::Sea(UserGameCommand::Start {
        auto_reactions: true,
    })
}
fn publication(s: &State, kind: Kind) -> Arc<Publication> {
    s.game_windows.as_ref().unwrap().slots[index(kind)]
        .observation
        .last
        .as_ref()
        .unwrap()
        .clone()
}
fn revision(s: &State, kind: Kind) -> u64 {
    publication(s, kind).revision
}

#[test]
fn per_game_projection_revisions_and_fences_are_independent() {
    let (mut state, mut commands) = fixture();
    let chess = publication(&state, Kind::Chess);
    let sea = publication(&state, Kind::SeaBattle);
    assert!(matches!(&chess.snapshot.game, GameView::Chess(_)));
    assert!(matches!(&sea.snapshot.game, GameView::SeaBattle(_)));
    assert_eq!(chess.revision, 1);
    assert_eq!(sea.revision, 1);
    state.sync_game_windows();
    assert!(Arc::ptr_eq(&chess, &publication(&state, Kind::Chess)));
    assert!(Arc::ptr_eq(&sea, &publication(&state, Kind::SeaBattle)));

    state.game_intent_fenced(Kind::Chess, chess.revision, Intent::White(false));
    assert!(!state.games_ui.chess().white);
    assert_eq!(revision(&state, Kind::Chess), chess.revision + 1);
    assert!(Arc::ptr_eq(&sea, &publication(&state, Kind::SeaBattle)));
    // Same-game stale action must not run; a different game's old revision is still valid.
    state.game_intent_fenced(Kind::Chess, chess.revision, Intent::White(true));
    assert!(!state.games_ui.chess().white);
    state.game_intent_fenced(
        Kind::SeaBattle,
        sea.revision,
        Intent::Orientation(Orientation::Vertical),
    );
    assert_eq!(
        state.games_ui.sea_battle().orientation,
        Orientation::Vertical
    );
    let sea_next = revision(&state, Kind::SeaBattle);
    let chess_next = revision(&state, Kind::Chess);
    state.game_intent_fenced(Kind::SeaBattle, sea.revision, sea_start());
    assert!(commands.try_recv().is_err());
    state.game_intent_fenced(Kind::SeaBattle, sea_next, sea_start());
    let Command::Game(Request {
        scope,
        ticket,
        action:
            Action::SeaBattle {
                at,
                action: UserGameCommand::Start { .. },
            },
    }) = commands.try_recv().unwrap()
    else {
        panic!("expected scoped sea command")
    };
    assert_eq!(scope.character, CharacterId::Kind);
    assert_eq!(scope.kind, Kind::SeaBattle);
    assert_eq!(state.games_ui.window(Kind::SeaBattle).scope(), Some(scope));
    assert_eq!(
        state.games_ui.window(Kind::SeaBattle).pending(),
        Some(ticket)
    );
    assert_eq!(
        at,
        state
            .games_ui
            .window(Kind::SeaBattle)
            .snapshot()
            .unwrap()
            .position
    );
    assert!(state.games_ui.sea_battle().window().busy());
    assert_eq!(revision(&state, Kind::Chess), chess_next);
    state.game_intent_fenced(Kind::Chess, chess_next, chess_start());
    let Command::Game(Request {
        scope,
        ticket,
        action:
            Action::Chess {
                at,
                action: ChessAction::Start { .. },
            },
    }) = commands.try_recv().unwrap()
    else {
        panic!("expected scoped chess command")
    };
    assert_eq!(scope.character, CharacterId::Crazy);
    assert_eq!(scope.kind, Kind::Chess);
    assert_eq!(state.games_ui.window(Kind::Chess).pending(), Some(ticket));
    assert_eq!(
        at,
        state
            .games_ui
            .window(Kind::Chess)
            .snapshot()
            .unwrap()
            .position
    );
    assert!(state.games_ui.chess().window().busy());
    println!(
        "independent game revisions: cross-kind intent reaches actual typed command channel, stale same-kind intent rejected"
    );
}

#[test]
fn game_policy_only_invalidates_the_affected_projection() {
    let (mut state, _) = fixture();
    let chess = publication(&state, Kind::Chess);
    let sea = publication(&state, Kind::SeaBattle);
    Arc::make_mut(state.settings.as_mut().unwrap())
        .values
        .minigames
        .chess = false;
    state.sync_game_windows();
    assert_eq!(revision(&state, Kind::Chess), chess.revision + 1);
    assert!(!publication(&state, Kind::Chess).snapshot.policy.start);
    assert!(Arc::ptr_eq(&sea, &publication(&state, Kind::SeaBattle)));
    let chess = publication(&state, Kind::Chess);
    Arc::make_mut(state.settings.as_mut().unwrap())
        .values
        .minigames
        .allow_with_unity = false;
    state.games_ui.link_sessions = Some(1);
    state.sync_game_windows();
    // Already-blocked chess does not change policy; the previously enabled sea window does.
    assert!(Arc::ptr_eq(&chess, &publication(&state, Kind::Chess)));
    assert_eq!(revision(&state, Kind::SeaBattle), sea.revision + 1);
    assert!(!publication(&state, Kind::SeaBattle).snapshot.policy.start);
    let sea = publication(&state, Kind::SeaBattle);
    state.locale = LocaleId::english();
    state.sync_game_windows();
    assert_eq!(revision(&state, Kind::Chess), chess.revision + 1);
    assert_eq!(revision(&state, Kind::SeaBattle), sea.revision + 1);
    let chess = publication(&state, Kind::Chess);
    let sea = publication(&state, Kind::SeaBattle);
    state.connection = Connection::Stopped;
    state.sync_game_windows();
    assert_eq!(revision(&state, Kind::Chess), chess.revision + 1);
    assert_eq!(revision(&state, Kind::SeaBattle), sea.revision + 1);
    assert!(!publication(&state, Kind::Chess).snapshot.policy.ready);
    assert!(!publication(&state, Kind::SeaBattle).snapshot.policy.ready);
}

#[test]
fn real_headless_windows_rebuild_only_for_their_own_publication() {
    let (mut state, _) = fixture();
    let (send, receive) = std::sync::mpsc::channel();
    let sender = send.clone();
    let mut chess = Runtime::new(
        GameWindow::test(Kind::Chess, &state, move |k, r, i| {
            sender.send((k, r, i)).unwrap();
        }),
        view,
        (620.0, 730.0),
        Env::new(true, 1.0),
    );
    let mut sea = Runtime::new(
        GameWindow::test(Kind::SeaBattle, &state, move |k, r, i| {
            send.send((k, r, i)).unwrap();
        }),
        view,
        (800.0, 650.0),
        Env::new(true, 1.0),
    );
    for rt in [&mut chess, &mut sea] {
        rt.add_font(
            include_bytes!("../../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
    }
    let old = [chess.stats.rebuilds, sea.stats.rebuilds];
    let sea_before = publication(&state, Kind::SeaBattle);
    let chess_before = publication(&state, Kind::Chess);
    let scope = state.games_ui.window(Kind::Chess).scope().unwrap();
    for _ in 0..4 {
        assert!(state.games_ui.observe(scope, empty_snapshot()));
        state.sync_game_window(Kind::Chess);
        let next = publication(&state, Kind::Chess);
        chess.update_if(|s, _| s.receive(next));
        chess.frame(0.016);
        sea.update_if(|s, _| s.observe_state(&state));
        sea.frame(0.016);
    }
    assert_eq!(chess.stats.rebuilds - old[0], 4);
    assert_eq!(sea.stats.rebuilds - old[1], 0);
    assert!(Arc::ptr_eq(&sea.state.publication, &sea_before));
    let current = publication(&state, Kind::Chess);
    assert!(Arc::ptr_eq(&chess.state.publication, &current));
    chess.update_if(|s, _| s.receive(chess_before));
    chess.frame(0.016);
    chess.update_if(|s, _| s.receive(sea_before.clone()));
    chess.frame(0.016);
    assert!(Arc::ptr_eq(&chess.state.publication, &current));
    assert_eq!(chess.stats.rebuilds - old[0], 4);
    // A real native control in the untouched game sends the same still-current revision.
    let (x, y) = sea.find("sea-auto").unwrap();
    sea.pointer_down(x, y);
    sea.pointer_up(x, y);
    sea.frame(0.016);
    let (kind, revision, intent) = receive.try_recv().unwrap();
    assert_eq!(kind, Kind::SeaBattle);
    assert_eq!(revision, sea_before.revision);
    assert!(matches!(intent, Intent::Auto));
    state.game_intent_fenced(kind, revision, intent);
    assert!(!state.games_ui.sea_battle().auto_reactions);
    let old = [chess.stats.rebuilds, sea.stats.rebuilds];
    chess.update_if(|s, _| s.observe_state(&state));
    chess.frame(0.016);
    sea.update_if(|s, _| s.observe_state(&state));
    sea.frame(0.016);
    assert_eq!(chess.stats.rebuilds - old[0], 0);
    assert_eq!(sea.stats.rebuilds - old[1], 1);
    println!(
        "4 chess changes -> 4 chess / 0 sea root rebuilds; 1 sea intent -> 0 chess / 1 sea rebuild; stale and wrong-kind publications rejected"
    );
}

#[test]
fn game_receipt_completion_and_shared_error_remain_observable() {
    let (mut state, commands) = fixture();
    let view = Arc::new(
        state
            .games_ui
            .window(Kind::SeaBattle)
            .snapshot()
            .unwrap()
            .clone(),
    );
    let scope = state.games_ui.window(Kind::SeaBattle).scope().unwrap();
    let ticket = Uuid::new_v4();
    let before = publication(&state, Kind::SeaBattle);
    assert!(state.games_ui.begin(scope, view.position, ticket));
    state.sync_game_window(Kind::SeaBattle);
    let result = || Completion::Applied {
        snapshot: view.clone(),
        warning: None,
    };
    let wrong = Scope {
        character: CharacterId::Crazy,
        ..scope
    };
    assert!(!state.games_ui.complete(wrong, ticket, result()));
    assert!(!state.games_ui.complete(scope, Uuid::new_v4(), result()));
    assert!(state.games_ui.window(Kind::SeaBattle).busy());
    assert!(!state.games_ui.observe(scope, view.clone()));
    assert!(state.games_ui.window(Kind::SeaBattle).busy());
    assert!(state.games_ui.complete(scope, ticket, result()));
    assert!(!state.games_ui.window(Kind::SeaBattle).busy());
    state.sync_game_window(Kind::SeaBattle);
    assert_eq!(revision(&state, Kind::SeaBattle), before.revision + 2);
    assert!(!state.games_ui.complete(scope, ticket, result()));
    drop(commands);
    let current = revision(&state, Kind::Chess);
    assert!(state.game_intent_fenced(Kind::Chess, current, chess_start()));
    assert!(state.error.is_some());
    assert!(!state.games_ui.chess().window().busy());
    assert_eq!(revision(&state, Kind::Chess), current);
    assert!(
        !state.game_intent_fenced(Kind::Chess, current, chess_start()),
        "identical dispatch error should not invalidate the main view again"
    );
    assert_eq!(revision(&state, Kind::Chess), current);
}

#[test]
fn old_window_publication_cannot_relabel_an_intent_after_reopen() {
    let (mut state, mut commands) = fixture();
    let (send, receive) = std::sync::mpsc::channel();
    let mut window = GameWindow::test(Kind::Chess, &state, move |k, r, i| {
        send.send((k, r, i)).unwrap();
    });
    let old = window.publication.revision;
    let first = state.games_ui.window(Kind::Chess).scope().unwrap();
    seed_window(&mut state, Kind::Chess, first.character);
    state.sync_game_window(Kind::Chess);
    let current = revision(&state, Kind::Chess);
    assert!(window.observe_state(&state));
    window.send_at(old, chess_start());
    assert!(receive.try_recv().is_err());
    state.game_intent_fenced(Kind::Chess, old, chess_start());
    assert!(commands.try_recv().is_err());
    window.send_at(current, chess_start());
    let (kind, revision, intent) = receive.try_recv().unwrap();
    state.game_intent_fenced(kind, revision, intent);
    let Command::Game(request) = commands.try_recv().unwrap() else {
        panic!("expected game command")
    };
    assert_ne!(request.scope.binding, first.binding);
    assert_eq!(request.scope.character, first.character);
}

#[test]
fn native_close_retires_only_its_binding_not_the_latest_publication() {
    let (mut state, _) = fixture();
    let kind = Kind::Chess;
    let first = state.games_ui.window(kind).scope().unwrap();
    let old = revision(&state, kind);
    seed_window(&mut state, kind, first.character);
    state.sync_game_window(kind);
    let second = state.games_ui.window(kind).scope().unwrap();
    assert_ne!(first, second);
    state.game_intent_fenced(kind, old, Intent::Hide(first));
    assert_eq!(state.games_ui.window(kind).scope(), Some(second));
    state.game_intent_fenced(kind, old, Intent::Hide(second));
    assert!(state.games_ui.window(kind).scope().is_none());
}
