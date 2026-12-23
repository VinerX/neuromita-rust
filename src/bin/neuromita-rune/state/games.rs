//! Adapt the game Feature's scoped intents and receipts to DesktopRuntime and native windows.
use super::super::{
    features::games::{Intent, MutationAction},
    game_windows::{Kind, WindowPolicy},
    settings_state::Tab,
    shell_route::SectionLease,
};
use super::State;
use crate::desktop_common::contracts::{
    Command,
    game::{Action, Observation, Request, Scope, WatchOwner},
};
use neuromita::{games::GameId, presentation::ChatSelection, settings::SettingsArea};
use uuid::Uuid;

impl State {
    pub(in crate::desktop) fn permits_game_start(&self, game: GameId) -> bool {
        self.engine_live()
            && self.settings.as_ref().is_some_and(|settings| {
                settings
                    .values
                    .minigames
                    .permits_start(game, self.games_ui.link_sessions.is_some_and(|n| n != 0))
            })
    }
    pub(in crate::desktop) fn sync_game_windows(&mut self) {
        self.sync_game_projection(None);
    }
    pub(in crate::desktop) fn sync_game_window(&mut self, kind: Kind) {
        self.sync_game_projection(Some(kind));
    }
    fn sync_game_projection(&mut self, kind: Option<Kind>) {
        if self.game_windows.is_none() {
            return;
        }
        let policy = WindowPolicy::from_state(self);
        self.game_windows.as_mut().unwrap().sync(
            kind,
            &policy,
            self.games_ui.chess(),
            self.games_ui.sea_battle(),
        );
    }
    pub(in crate::desktop) fn open_game_at(
        &mut self,
        kind: Kind,
        binding: Option<SectionLease>,
        selection: Option<ChatSelection>,
    ) {
        if !self.engine_live()
            || self.mount().settings() != Some(Tab::Section(SettingsArea::Games))
            || !binding.is_some_and(|binding| {
                binding.key == "game-minigames" && binding.open && self.admits_section(binding)
            })
            || self.selection != selection
            || self.game_windows.is_none()
        {
            return;
        }
        let Some(selection) = selection else {
            return;
        };
        let scope = Scope {
            kind,
            character: selection.character,
            binding: Uuid::new_v4(),
        };
        let ticket = Uuid::new_v4();
        let watch = WatchOwner::default();
        if self.dispatch(Command::Game(Request {
            scope,
            ticket,
            action: Action::Inspect(watch.lease()),
        })) {
            self.games_ui.opened(scope, ticket, watch);
            self.sync_game_window(kind);
            self.game_windows.as_ref().unwrap().open(kind);
        }
    }
    pub(in crate::desktop) fn game_intent_fenced(
        &mut self,
        kind: Kind,
        revision: u64,
        intent: Intent,
    ) -> bool {
        if let Intent::Hide(scope) = &intent {
            if scope.kind == kind && self.games_ui.window(kind).scope() == Some(*scope) {
                self.games_ui.hide(kind);
                self.sync_game_window(kind);
            }
            return false;
        }
        if !self
            .game_windows
            .as_ref()
            .is_some_and(|windows| windows.accepts(kind, revision))
        {
            return false;
        }
        if !self.engine_live() {
            return false;
        }
        let previous_error = self.error.clone();
        let start_allowed = self.permits_game_start(kind);
        if let Some(mutation) = self.games_ui.plan(kind, intent, start_allowed) {
            let ticket = Uuid::new_v4();
            let action = match mutation.action {
                MutationAction::Chess(action) => Action::Chess {
                    at: mutation.at,
                    action,
                },
                MutationAction::SeaBattle(action) => Action::SeaBattle {
                    at: mutation.at,
                    action,
                },
            };
            if self.dispatch(Command::Game(Request {
                scope: mutation.scope,
                ticket,
                action,
            })) {
                assert!(
                    self.games_ui.begin(mutation.scope, mutation.at, ticket),
                    "synchronous game admission changed during dispatch"
                );
            }
        }
        self.sync_game_window(kind);
        previous_error != self.error
    }
    pub(super) fn observe_game(&mut self, scope: Scope, observation: Observation) -> bool {
        match observation {
            Observation::Completed { ticket, result } => {
                self.games_ui.complete(scope, ticket, result)
            }
            Observation::Snapshot(snapshot) => self.games_ui.observe(scope, snapshot),
        }
    }
}
