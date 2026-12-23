//! Explicit window binding, operation ticket and owner observation for native game windows.
use neuromita::{
    character::CharacterId,
    games::{GameId, GamePosition, UserGameCommand},
    presentation::{ChessAction, GameSnapshot},
};
use std::sync::{Arc, Weak};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scope {
    pub kind: GameId,
    pub character: CharacterId,
    pub binding: Uuid,
}

/// The UI owner retains the strong token. Desktop observation holds only the weak lease.
/// Dropping the owner retires observation without requiring a bounded command queue slot.
#[derive(Default)]
pub struct WatchOwner(Arc<()>);
#[derive(Debug)]
pub struct WatchLease(Weak<()>);
impl WatchOwner {
    pub fn lease(&self) -> WatchLease {
        WatchLease(Arc::downgrade(&self.0))
    }
}
impl WatchLease {
    pub fn live(&self) -> bool {
        self.0.strong_count() != 0
    }
}

#[derive(Debug)]
pub enum Action {
    Inspect(WatchLease),
    Chess {
        at: GamePosition,
        action: ChessAction,
    },
    SeaBattle {
        at: GamePosition,
        action: UserGameCommand,
    },
}

#[derive(Debug)]
pub struct Request {
    pub scope: Scope,
    pub ticket: Uuid,
    pub action: Action,
}

pub enum Completion {
    Applied {
        snapshot: Arc<GameSnapshot>,
        warning: Option<String>,
    },
    Failed {
        error: String,
        current: Option<Arc<GameSnapshot>>,
    },
}

pub enum Observation {
    Completed { ticket: Uuid, result: Completion },
    Snapshot(Arc<GameSnapshot>),
}
