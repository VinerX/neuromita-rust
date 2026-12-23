use super::{ChatApiState, RequestHandle, RequestSource, SubmitError};
use crate::{
    character::{CharacterError, CharacterRegistry},
    games::{
        GameError, GameExpectation, GameKey, GamePolicy, GamePosition, GameReceipt, UserGameCommand,
    },
    identity::CharacterId,
};
use std::sync::Arc;

/// Result of one owner command. `reaction` reports whether the ordinary
/// reaction admission accepted (or rejected) the requested follow-up; the
/// committed player action is never rolled back by a full chat queue.
pub struct GameOutcome {
    pub receipt: GameReceipt,
    pub reaction: Option<Result<RequestHandle, SubmitError>>,
}

impl std::fmt::Debug for GameOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GameOutcome")
            .field("receipt", &self.receipt)
            .field("reaction", &self.reaction.as_ref().map(|_| "submitted"))
            .finish()
    }
}

/// Instance-bound game operations. The character mailbox remains the game owner.
#[derive(Clone)]
pub struct GameActions {
    characters: CharacterRegistry,
    admission: Arc<ChatApiState>,
    policy: Arc<GamePolicy>,
}

impl GameActions {
    pub(crate) fn new(
        characters: CharacterRegistry,
        admission: Arc<ChatApiState>,
        policy: Arc<GamePolicy>,
    ) -> Self {
        Self {
            characters,
            admission,
            policy,
        }
    }

    pub async fn command(
        &self,
        character: CharacterId,
        command: UserGameCommand,
    ) -> Result<GameOutcome, GameError> {
        self.command_with_expectation(character, command, GameExpectation::Any)
            .await
    }

    pub async fn command_at(
        &self,
        character: CharacterId,
        expected: Option<GameKey>,
        command: UserGameCommand,
    ) -> Result<GameOutcome, GameError> {
        self.command_with_expectation(character, command, GameExpectation::Exact(expected))
            .await
    }

    pub async fn command_at_position(
        &self,
        character: CharacterId,
        expected: GamePosition,
        command: UserGameCommand,
    ) -> Result<GameOutcome, GameError> {
        self.command_with_expectation(character, command, GameExpectation::Position(expected))
            .await
    }

    async fn command_with_expectation(
        &self,
        character: CharacterId,
        command: UserGameCommand,
        expected: GameExpectation,
    ) -> Result<GameOutcome, GameError> {
        let handle = self
            .characters
            .get(character)
            .ok_or(GameError::Unavailable)?;
        let reply = handle
            .game_with_expectation(command, expected)
            .await
            .map_err(map_character)?;
        let reaction = reply.invite.and_then(|invite| {
            self.admission.submit_game_invite(
                &self.policy,
                character,
                invite,
                RequestSource::Presenter,
            )
        });
        Ok(GameOutcome {
            receipt: reply.receipt,
            reaction,
        })
    }

    pub async fn view(&self, character: CharacterId) -> Result<GameReceipt, GameError> {
        let handle = self
            .characters
            .get(character)
            .ok_or(GameError::Unavailable)?;
        handle.game_view().await.map_err(map_character)
    }
}

fn map_character(error: CharacterError) -> GameError {
    match error {
        CharacterError::InvalidGame(error) => error,
        CharacterError::Unavailable => GameError::Unavailable,
        CharacterError::StaleState => GameError::StaleState,
        other => GameError::Internal(other.to_string()),
    }
}
