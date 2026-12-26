//! Game-window admission and local drafts. All game rules and durable sessions stay in Core.
use crate::desktop_common::contracts::game::{Completion, Scope, WatchOwner};
use neuromita::{
    character::CharacterId,
    games::{
        GameId, GamePosition, UserGameCommand,
        chess::{ChessDifficulty, ChessProjection, ChessResult},
        seabattle::Orientation,
    },
    presentation::{ChessAction, GameSnapshot},
};
use std::sync::Arc;
use uuid::Uuid;

pub enum Intent {
    Chess(ChessAction),
    Square(String),
    White(bool),
    Difficulty(ChessDifficulty),
    Promotion(String),
    Sea(UserGameCommand),
    Length(u8),
    Orientation(Orientation),
    Auto,
    Hide(Scope),
}

pub enum MutationAction {
    Chess(ChessAction),
    SeaBattle(UserGameCommand),
}

pub struct Mutation {
    pub scope: Scope,
    pub at: GamePosition,
    pub action: MutationAction,
}

#[derive(Default, Clone, PartialEq, Eq)]
pub struct WindowState {
    scope: Option<Scope>,
    pending: Option<Uuid>,
    snapshot: Option<Arc<GameSnapshot>>,
    error: Option<String>,
}
impl WindowState {
    pub fn scope(&self) -> Option<Scope> {
        self.scope
    }
    pub fn character(&self) -> Option<CharacterId> {
        self.scope.map(|scope| scope.character)
    }
    #[cfg(test)]
    pub fn pending(&self) -> Option<Uuid> {
        self.pending
    }
    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }
    pub fn snapshot(&self) -> Option<&GameSnapshot> {
        self.snapshot.as_deref()
    }
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    fn open(&mut self, scope: Scope, ticket: Uuid) {
        *self = Self {
            scope: Some(scope),
            pending: Some(ticket),
            ..Self::default()
        };
    }
    fn mutation_origin(&self) -> Option<(Scope, GamePosition)> {
        if self.busy() {
            return None;
        }
        Some((self.scope?, self.snapshot()?.position))
    }
    fn begin(&mut self, scope: Scope, at: GamePosition, ticket: Uuid) -> bool {
        if self.mutation_origin() != Some((scope, at)) {
            return false;
        }
        self.pending = Some(ticket);
        self.error = None;
        true
    }
    fn complete(&mut self, scope: Scope, ticket: Uuid, result: Completion) -> bool {
        if self.scope != Some(scope) || self.pending != Some(ticket) {
            return false;
        }
        self.pending = None;
        match result {
            Completion::Applied { snapshot, warning } => {
                self.snapshot = Some(snapshot);
                self.error = warning;
            }
            Completion::Failed { error, current } => {
                self.snapshot = current;
                self.error = Some(error);
            }
        }
        true
    }
    fn observe(&mut self, scope: Scope, snapshot: Arc<GameSnapshot>) -> bool {
        if self.scope != Some(scope) || self.busy() || self.snapshot.as_ref() == Some(&snapshot) {
            return false;
        }
        self.snapshot = Some(snapshot);
        true
    }
    fn interrupted(&mut self, error: &str) {
        let was_bound = self.scope.is_some();
        *self = Self::default();
        if was_bound {
            self.error = Some(error.into());
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct ChessUi {
    window: WindowState,
    pub white: bool,
    pub difficulty: ChessDifficulty,
    pub selected: Option<String>,
    pub promotion: String,
}
impl Default for ChessUi {
    fn default() -> Self {
        Self {
            window: WindowState::default(),
            white: true,
            difficulty: ChessDifficulty::Medium,
            selected: None,
            promotion: "q".into(),
        }
    }
}
impl ChessUi {
    pub fn window(&self) -> &WindowState {
        &self.window
    }
    pub fn game(&self) -> Option<&ChessProjection> {
        self.window.snapshot()?.chess.as_deref()
    }
    fn square(&mut self, square: String) -> Option<ChessAction> {
        let game = self.game()?;
        if !game.player_turn() || game.view.result != ChessResult::Ongoing {
            return None;
        }
        if self.selected.as_ref() == Some(&square) {
            self.selected = None;
            return None;
        }
        if let Some(from) = self.selected.clone() {
            let prefix = format!("{from}{square}");
            let promotion = self.promotion.clone();
            if game
                .view
                .legal_uci
                .iter()
                .any(|uci| uci == &prefix || uci == &format!("{prefix}{promotion}"))
            {
                return Some(ChessAction::Move {
                    from,
                    to: square,
                    promotion,
                });
            }
        }
        if game
            .view
            .legal_uci
            .iter()
            .any(|uci| uci.starts_with(&square))
        {
            self.selected = Some(square);
        }
        None
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct SeaBattleUi {
    window: WindowState,
    pub length: u8,
    pub orientation: Orientation,
    pub auto_reactions: bool,
}
impl Default for SeaBattleUi {
    fn default() -> Self {
        Self {
            window: WindowState::default(),
            length: 4,
            orientation: Orientation::Horizontal,
            auto_reactions: true,
        }
    }
}
impl SeaBattleUi {
    pub fn window(&self) -> &WindowState {
        &self.window
    }
}

#[derive(Default)]
pub struct GameUi {
    pub link_sessions: Option<usize>,
    chess: ChessUi,
    sea_battle: SeaBattleUi,
    watches: [Option<WatchOwner>; 2],
}
impl GameUi {
    pub fn chess(&self) -> &ChessUi {
        &self.chess
    }
    pub fn sea_battle(&self) -> &SeaBattleUi {
        &self.sea_battle
    }
    pub fn window(&self, kind: GameId) -> &WindowState {
        match kind {
            GameId::Chess => &self.chess.window,
            GameId::SeaBattle => &self.sea_battle.window,
        }
    }
    fn window_mut(&mut self, kind: GameId) -> &mut WindowState {
        match kind {
            GameId::Chess => &mut self.chess.window,
            GameId::SeaBattle => &mut self.sea_battle.window,
        }
    }
    fn watch_index(kind: GameId) -> usize {
        match kind {
            GameId::Chess => 0,
            GameId::SeaBattle => 1,
        }
    }
    pub fn opened(&mut self, scope: Scope, ticket: Uuid, watch: WatchOwner) {
        self.watches[Self::watch_index(scope.kind)] = Some(watch);
        self.window_mut(scope.kind).open(scope, ticket);
        if scope.kind == GameId::Chess {
            self.chess.selected = None;
        }
    }
    pub fn hide(&mut self, kind: GameId) {
        self.watches[Self::watch_index(kind)] = None;
        *self.window_mut(kind) = WindowState::default();
        if kind == GameId::Chess {
            self.chess.selected = None;
        }
    }
    pub fn interrupted(&mut self, error: &str) {
        self.watches = [None, None];
        self.link_sessions = None;
        self.chess.window.interrupted(error);
        self.chess.selected = None;
        self.sea_battle.window.interrupted(error);
    }
    pub fn plan(&mut self, kind: GameId, intent: Intent, start_allowed: bool) -> Option<Mutation> {
        let (scope, at) = self.window(kind).mutation_origin()?;
        let action = match (kind, intent) {
            (GameId::Chess, Intent::Chess(action)) => {
                match &action {
                    ChessAction::Inspect => return None,
                    ChessAction::Start { .. }
                        if !start_allowed || self.chess.window.snapshot()?.sea_battle.is_some() =>
                    {
                        return None;
                    }
                    ChessAction::Close | ChessAction::Move { .. }
                        if self.chess.game().is_none() =>
                    {
                        return None;
                    }
                    _ => {}
                }
                MutationAction::Chess(action)
            }
            (GameId::Chess, Intent::Square(square)) => {
                MutationAction::Chess(self.chess.square(square)?)
            }
            (GameId::Chess, Intent::White(value)) => {
                self.chess.white = value;
                return None;
            }
            (GameId::Chess, Intent::Difficulty(value)) => {
                self.chess.difficulty = value;
                return None;
            }
            (GameId::Chess, Intent::Promotion(value)) => {
                if matches!(value.as_str(), "q" | "r" | "b" | "n") {
                    self.chess.promotion = value;
                }
                return None;
            }
            (GameId::SeaBattle, Intent::Sea(action)) => {
                let snapshot = self.sea_battle.window.snapshot()?;
                match &action {
                    UserGameCommand::Chess(_) => return None,
                    UserGameCommand::Start { .. }
                        if !start_allowed || snapshot.position.key.is_some() =>
                    {
                        return None;
                    }
                    UserGameCommand::Start { .. } => {}
                    _ if snapshot.sea_battle.is_none() => return None,
                    _ => {}
                }
                MutationAction::SeaBattle(action)
            }
            (GameId::SeaBattle, Intent::Length(value)) => {
                if (1..=4).contains(&value) {
                    self.sea_battle.length = value;
                }
                return None;
            }
            (GameId::SeaBattle, Intent::Orientation(value)) => {
                self.sea_battle.orientation = value;
                return None;
            }
            (GameId::SeaBattle, Intent::Auto) => {
                if at.key.is_none() {
                    self.sea_battle.auto_reactions = !self.sea_battle.auto_reactions;
                }
                return None;
            }
            _ => return None,
        };
        Some(Mutation { scope, at, action })
    }
    pub fn begin(&mut self, scope: Scope, at: GamePosition, ticket: Uuid) -> bool {
        let accepted = self.window_mut(scope.kind).begin(scope, at, ticket);
        if accepted && scope.kind == GameId::Chess {
            self.chess.selected = None;
        }
        accepted
    }
    pub fn complete(&mut self, scope: Scope, ticket: Uuid, result: Completion) -> bool {
        let accepted = self.window_mut(scope.kind).complete(scope, ticket, result);
        if accepted && scope.kind == GameId::Chess {
            self.chess.selected = None;
        }
        accepted
    }
    pub fn observe(&mut self, scope: Scope, snapshot: Arc<GameSnapshot>) -> bool {
        let changed = self.window_mut(scope.kind).observe(scope, snapshot);
        if changed && scope.kind == GameId::Chess {
            self.chess.selected = None;
        }
        changed
    }
}
