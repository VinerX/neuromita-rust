//! Actual game-window owner: no renderer or desktop executor required.
#[allow(dead_code)]
#[path = "../src/bin/desktop-common/contracts/game.rs"]
pub mod game_contract;
mod desktop_common {
    pub mod contracts {
        pub use crate::game_contract as game;
    }
}
#[allow(dead_code)]
#[path = "../src/bin/neuromita-rune/features/games.rs"]
mod games;

use game_contract::{Completion, Scope};
use games::{GameUi, Intent, MutationAction};
use neuromita::{
    character::CharacterId,
    games::{GameId, GamePosition, UserGameCommand, chess::ChessDifficulty},
    presentation::{ChessAction, GameSnapshot},
    timeline::domain::BranchId,
};
use std::sync::Arc;
use uuid::Uuid;

fn scope(kind: GameId, character: CharacterId) -> Scope {
    Scope {
        kind,
        character,
        binding: Uuid::new_v4(),
    }
}
fn empty() -> Arc<GameSnapshot> {
    Arc::new(GameSnapshot {
        position: GamePosition {
            branch: BranchId::new(),
            key: None,
            next_generation: 0,
            auto_reactions: false,
        },
        chess: None,
        sea_battle: None,
    })
}
fn applied(snapshot: &Arc<GameSnapshot>) -> Completion {
    Completion::Applied {
        snapshot: snapshot.clone(),
        warning: None,
    }
}
fn open(ui: &mut GameUi, scope: Scope, snapshot: &Arc<GameSnapshot>) {
    let ticket = Uuid::new_v4();
    ui.opened(scope, ticket, game_contract::WatchOwner::default());
    assert!(ui.complete(scope, ticket, applied(snapshot)));
}
fn start() -> Intent {
    Intent::Chess(ChessAction::Start {
        player_white: true,
        difficulty: ChessDifficulty::Medium,
    })
}

#[test]
fn exact_binding_ticket_and_single_flight() {
    let mut ui = GameUi::default();
    let chess = scope(GameId::Chess, CharacterId::Crazy);
    let sea = scope(GameId::SeaBattle, CharacterId::Kind);
    let snapshot = empty();
    let ticket = Uuid::new_v4();
    ui.opened(chess, ticket, game_contract::WatchOwner::default());
    open(&mut ui, sea, &snapshot);
    assert!(!ui.complete(sea, ticket, applied(&snapshot)));
    assert!(!ui.complete(
        Scope {
            character: CharacterId::Kind,
            ..chess
        },
        ticket,
        applied(&snapshot)
    ));
    assert!(!ui.complete(chess, Uuid::new_v4(), applied(&snapshot)));
    assert!(!ui.observe(chess, snapshot.clone()));
    assert!(ui.plan(GameId::Chess, start(), true).is_none());
    assert!(ui.complete(chess, ticket, applied(&snapshot)));
    assert!(!ui.complete(chess, ticket, applied(&snapshot)));
    assert!(ui.plan(GameId::Chess, start(), false).is_none());
    let mutation = ui.plan(GameId::Chess, start(), true).unwrap();
    assert_eq!(mutation.scope, chess);
    assert_eq!(mutation.at, snapshot.position);
    assert!(matches!(
        mutation.action,
        MutationAction::Chess(ChessAction::Start { .. })
    ));
    assert!(!ui.begin(chess, empty().position, ticket));
    let next = Uuid::new_v4();
    assert!(ui.begin(chess, mutation.at, next));
    assert!(!ui.begin(chess, mutation.at, ticket));
    assert!(!ui.observe(chess, empty()));
    let current = empty();
    assert!(ui.complete(
        chess,
        next,
        Completion::Failed {
            error: "stale".into(),
            current: Some(current.clone())
        }
    ));
    assert_eq!(ui.window(GameId::Chess).snapshot(), Some(current.as_ref()));
    assert_eq!(ui.window(GameId::Chess).error(), Some("stale"));
    assert_eq!(
        ui.window(GameId::SeaBattle).snapshot(),
        Some(snapshot.as_ref())
    );
}

#[test]
fn reopen_and_interruption_retire_old_operations() {
    let mut ui = GameUi::default();
    let first = scope(GameId::Chess, CharacterId::Crazy);
    let snapshot = empty();
    let ticket = Uuid::new_v4();
    ui.opened(first, ticket, game_contract::WatchOwner::default());
    ui.hide(GameId::Chess);
    let second = scope(GameId::Chess, CharacterId::Crazy);
    let next = Uuid::new_v4();
    ui.opened(second, next, game_contract::WatchOwner::default());
    assert!(!ui.complete(first, ticket, applied(&snapshot)));
    assert!(!ui.observe(first, snapshot.clone()));
    assert_eq!(ui.window(GameId::Chess).pending(), Some(next));
    assert!(ui.complete(second, next, applied(&snapshot)));
    let third = scope(GameId::Chess, CharacterId::Kind);
    ui.opened(third, ticket, game_contract::WatchOwner::default());
    ui.interrupted("connection lost");
    assert!(!ui.complete(third, ticket, applied(&snapshot)));
    assert!(ui.window(GameId::Chess).scope().is_none());
    assert_eq!(ui.window(GameId::Chess).error(), Some("connection lost"));
}

#[test]
fn sea_drafts_and_failure_recovery_require_observed_slot() {
    let mut ui = GameUi::default();
    let sea = scope(GameId::SeaBattle, CharacterId::Kind);
    let snapshot = empty();
    open(&mut ui, sea, &snapshot);
    assert!(
        ui.plan(GameId::SeaBattle, Intent::Sea(UserGameCommand::Close), true)
            .is_none()
    );
    assert!(
        ui.plan(GameId::SeaBattle, Intent::Length(0), true)
            .is_none()
    );
    assert_eq!(ui.sea_battle().length, 4);
    assert!(ui.plan(GameId::SeaBattle, Intent::Auto, true).is_none());
    assert!(!ui.sea_battle().auto_reactions);
    let intent = || {
        Intent::Sea(UserGameCommand::Start {
            auto_reactions: false,
        })
    };
    assert!(ui.plan(GameId::SeaBattle, intent(), false).is_none());
    let mutation = ui.plan(GameId::SeaBattle, intent(), true).unwrap();
    assert_eq!(mutation.scope, sea);
    let ticket = Uuid::new_v4();
    assert!(ui.begin(sea, mutation.at, ticket));
    assert!(ui.complete(
        sea,
        ticket,
        Completion::Failed {
            error: "unavailable".into(),
            current: None
        }
    ));
    assert!(ui.plan(GameId::SeaBattle, intent(), true).is_none());
    assert!(ui.observe(sea, snapshot.clone()));
    assert!(!ui.observe(sea, snapshot));
    assert!(ui.plan(GameId::SeaBattle, intent(), true).is_some());
}

#[test]
fn game_observation_leases_retire_without_retiring_cloned_views_or_other_games() {
    use game_contract::WatchOwner;
    let mut ui = GameUi::default();
    let chess = scope(GameId::Chess, CharacterId::Crazy);
    let sea = scope(GameId::SeaBattle, CharacterId::Kind);
    let owner = WatchOwner::default();
    let lease = owner.lease();
    ui.opened(chess, Uuid::new_v4(), owner);
    let view = ui.chess().clone();
    let owner = WatchOwner::default();
    let sea_lease = owner.lease();
    ui.opened(sea, Uuid::new_v4(), owner);
    assert!(lease.live() && sea_lease.live());
    ui.hide(GameId::Chess);
    assert!(!lease.live() && sea_lease.live());
    assert_eq!(view.window().scope(), Some(chess));
    let owner = WatchOwner::default();
    let next = owner.lease();
    ui.opened(chess, Uuid::new_v4(), owner);
    assert!(next.live() && !lease.live());
    ui.interrupted("connection lost");
    assert!(!next.live() && !sea_lease.live());
}
