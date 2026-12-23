use super::contracts::Update;
#[cfg(feature = "rune-ui")]
use super::contracts::game::{Action, Completion, Observation, Request, Scope, WatchLease};
#[cfg(not(feature = "rune-ui"))]
use neuromita::character::CharacterId;
use neuromita::{
    game_link::GameLinkHandle,
    presentation::{CharactersPresenter, ChessAction, GuiPresenter},
    request::GameActions,
};
#[cfg(feature = "rune-ui")]
use neuromita::{
    games::{GameId, UserGameCommand},
    presentation::GameSnapshot,
};
#[cfg(feature = "rune-ui")]
use std::sync::Arc;

pub(super) struct GameTasks<'a> {
    characters: &'a CharactersPresenter,
    #[cfg(feature = "rune-ui")]
    actions: &'a GameActions,
    #[cfg(not(feature = "rune-ui"))]
    chess_character: CharacterId,
    #[cfg(feature = "rune-ui")]
    watches: [Option<GameWatch>; 2],
    #[cfg(feature = "rune-ui")]
    link: Option<GameLinkHandle>,
    #[cfg(feature = "rune-ui")]
    link_updates: Option<tokio::sync::watch::Receiver<()>>,
    #[cfg(feature = "rune-ui")]
    retry_updates: Option<tokio::sync::watch::Receiver<Option<neuromita::game_link::UnityRetry>>>,
    #[cfg(feature = "rune-ui")]
    sessions: Option<usize>,
}
#[cfg(feature = "rune-ui")]
struct GameWatch {
    scope: Scope,
    lease: WatchLease,
    last: Option<Arc<GameSnapshot>>,
}

#[cfg(feature = "rune-ui")]
fn index(kind: GameId) -> usize {
    match kind {
        GameId::Chess => 0,
        GameId::SeaBattle => 1,
    }
}

impl<'a> GameTasks<'a> {
    pub(super) fn new(
        api: &'a GuiPresenter,
        #[cfg(not(feature = "rune-ui"))] character: CharacterId,
        link: Option<GameLinkHandle>,
    ) -> Self {
        #[cfg(feature = "rune-ui")]
        let link_updates = link.as_ref().map(GameLinkHandle::observe_connections);
        #[cfg(feature = "rune-ui")]
        let sessions = link.as_ref().map(GameLinkHandle::connected_sessions);
        #[cfg(not(feature = "rune-ui"))]
        let _ = link;
        Self {
            characters: &api.characters,
            #[cfg(feature = "rune-ui")]
            actions: &api.games,
            #[cfg(not(feature = "rune-ui"))]
            chess_character: character,
            #[cfg(feature = "rune-ui")]
            watches: [None, None],
            #[cfg(feature = "rune-ui")]
            retry_updates: link.as_ref().map(GameLinkHandle::observe_unity_retry),
            #[cfg(feature = "rune-ui")]
            link,
            #[cfg(feature = "rune-ui")]
            link_updates,
            #[cfg(feature = "rune-ui")]
            sessions,
        }
    }
    pub(super) fn initial(&mut self, publish: &impl Fn(Update)) {
        #[cfg(feature = "rune-ui")]
        {
            self.sessions = self.link.as_ref().map(GameLinkHandle::connected_sessions);
            publish(Update::GameLinkSessions(self.sessions));
            if let Some(retries) = &mut self.retry_updates {
                publish(Update::UnityRetry(*retries.borrow_and_update()));
            }
        }
        #[cfg(not(feature = "rune-ui"))]
        let _ = publish;
    }
    #[cfg(not(feature = "rune-ui"))]
    pub(super) async fn chess(
        &mut self,
        character: CharacterId,
        action: ChessAction,
        publish: &impl Fn(Update),
    ) {
        if matches!(action, ChessAction::Inspect) {
            self.chess_character = character;
        }
        let result = self
            .characters
            .chess_action(self.chess_character, action)
            .await
            .map(|p| p.map(Box::new))
            .map_err(|e| e.to_string());
        publish(Update::Chess(result));
    }
    #[cfg(feature = "rune-ui")]
    pub(super) async fn execute(&mut self, request: Request, publish: &impl Fn(Update)) {
        let Request {
            scope,
            ticket,
            action,
        } = request;
        let slot = &mut self.watches[index(scope.kind)];
        let result = match action {
            Action::Inspect(lease) => {
                if !lease.live() {
                    return;
                }
                *slot = Some(GameWatch {
                    scope,
                    lease,
                    last: None,
                });
                self.actions
                    .view(scope.character)
                    .await
                    .map(|receipt| (receipt, None))
                    .map_err(|error| error.to_string())
            }
            _ if slot.as_ref().is_none_or(|watch| watch.scope != scope) => {
                publish(Update::Game(
                    scope,
                    Observation::Completed {
                        ticket,
                        result: Completion::Failed {
                            error: "Game window binding changed".into(),
                            current: None,
                        },
                    },
                ));
                return;
            }
            Action::Chess { at, action }
                if scope.kind == GameId::Chess && !matches!(&action, ChessAction::Inspect) =>
            {
                self.characters
                    .chess_action_at(scope.character, action, at)
                    .await
                    .map(|receipt| (receipt, None))
                    .map_err(|error| error.to_string())
            }
            Action::SeaBattle { at, action }
                if scope.kind == GameId::SeaBattle
                    && !matches!(&action, UserGameCommand::Chess(_)) =>
            {
                self.actions
                    .command_at_position(scope.character, at, action)
                    .await
                    .map(|outcome| {
                        let warning = outcome
                            .reaction
                            .and_then(Result::err)
                            .map(|error| error.to_string());
                        (outcome.receipt, warning)
                    })
                    .map_err(|error| error.to_string())
            }
            _ => Err("Game action does not match window kind".into()),
        }
        .map(|(receipt, warning)| (Arc::new(GameSnapshot::from(receipt)), warning));
        let watch = slot.as_mut().expect("admitted game binding");
        let result = match result {
            Ok((snapshot, warning)) => {
                watch.last = watch.lease.live().then(|| snapshot.clone());
                Completion::Applied { snapshot, warning }
            }
            Err(error) => {
                // A failed command may follow an external or partially committed owner change.
                // Re-read before publishing the terminal receipt, not as a second UI operation.
                let current = self
                    .actions
                    .view(scope.character)
                    .await
                    .ok()
                    .map(|receipt| Arc::new(GameSnapshot::from(receipt)));
                watch.last = if watch.lease.live() {
                    current.clone()
                } else {
                    None
                };
                Completion::Failed { error, current }
            }
        };
        publish(Update::Game(
            scope,
            Observation::Completed { ticket, result },
        ));
    }

    #[cfg(feature = "rune-ui")]
    async fn refresh_watch(
        actions: &GameActions,
        watch: &mut GameWatch,
        publish: &impl Fn(Update),
    ) {
        if !watch.lease.live() {
            watch.last = None;
            return;
        }
        if let Ok(receipt) = actions.view(watch.scope.character).await {
            if !watch.lease.live() {
                watch.last = None;
                return;
            }
            let snapshot = Arc::new(GameSnapshot::from(receipt));
            if watch.last.as_ref() != Some(&snapshot) {
                watch.last = Some(snapshot.clone());
                publish(Update::Game(watch.scope, Observation::Snapshot(snapshot)));
            }
        }
    }

    #[cfg(feature = "rune-ui")]
    pub(super) async fn refresh(&mut self, publish: &impl Fn(Update)) {
        for watch in self.watches.iter_mut().flatten() {
            Self::refresh_watch(self.actions, watch, publish).await;
        }
    }
    pub(super) async fn connections_changed(
        &mut self,
    ) -> Result<(), tokio::sync::watch::error::RecvError> {
        #[cfg(feature = "rune-ui")]
        if let (Some(updates), Some(retries)) = (&mut self.link_updates, &mut self.retry_updates) {
            return tokio::select! {
                result = updates.changed() => result,
                result = retries.changed() => result,
            };
        }
        std::future::pending().await
    }
    pub(super) fn publish_connections(
        &mut self,
        changed: Result<(), tokio::sync::watch::error::RecvError>,
        publish: &impl Fn(Update),
    ) -> Result<(), String> {
        changed.map_err(|_| "GameLink observation closed")?;
        #[cfg(feature = "rune-ui")]
        {
            if let Some(retries) = &mut self.retry_updates {
                publish(Update::UnityRetry(*retries.borrow_and_update()));
            }
            let sessions = self.link.as_ref().map(GameLinkHandle::connected_sessions);
            if sessions != self.sessions {
                self.sessions = sessions;
                publish(Update::GameLinkSessions(sessions));
            }
        }
        #[cfg(not(feature = "rune-ui"))]
        let _ = publish;
        Ok(())
    }
}
