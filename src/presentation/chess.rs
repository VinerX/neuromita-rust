use serde::{Deserialize, Serialize};

use crate::{
    character::{CharacterError, CharacterId},
    games::{
        GameError, GameExpectation, GamePosition, GameReceipt, UserGameCommand,
        chess::{ChessDifficulty, ChessProjection, ChessResult, ChessUserCommand, basic_reply},
    },
};

use super::CharactersPresenter;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum ChessAction {
    Inspect,
    Start {
        player_white: bool,
        difficulty: ChessDifficulty,
    },
    Move {
        from: String,
        to: String,
        promotion: String,
    },
    Close,
}

impl CharactersPresenter {
    pub async fn chess_action(
        &self,
        id: CharacterId,
        action: ChessAction,
    ) -> Result<Option<ChessProjection>, CharacterError> {
        Ok(self
            .chess_action_with_expectation(id, action, GameExpectation::Any)
            .await?
            .chess)
    }

    pub async fn chess_action_at(
        &self,
        id: CharacterId,
        action: ChessAction,
        expected: GamePosition,
    ) -> Result<GameReceipt, CharacterError> {
        self.chess_action_with_expectation(id, action, GameExpectation::Position(expected))
            .await
    }

    async fn chess_action_with_expectation(
        &self,
        id: CharacterId,
        action: ChessAction,
        expected: GameExpectation,
    ) -> Result<GameReceipt, CharacterError> {
        let character = self.get(id)?;
        let command = match action {
            ChessAction::Inspect => {
                let receipt = character.game_view().await?;
                if !expected.accepts(receipt.position()) {
                    return Err(CharacterError::InvalidGame(GameError::StaleState));
                }
                return Ok(receipt);
            }
            ChessAction::Start {
                player_white,
                difficulty,
            } => ChessUserCommand::Start {
                player_white,
                difficulty,
                auto_engine: true,
                auto_reactions: false,
            },
            ChessAction::Move {
                from,
                to,
                promotion,
            } => {
                if from.len() != 2
                    || to.len() != 2
                    || !matches!(promotion.as_str(), "" | "q" | "r" | "b" | "n")
                {
                    return Err(CharacterError::InvalidGame(GameError::Invalid(
                        "invalid chess move coordinates",
                    )));
                }
                let receipt = character.game_view().await?;
                if !expected.accepts(receipt.position()) {
                    return Err(CharacterError::InvalidGame(GameError::StaleState));
                }
                let view = receipt
                    .chess
                    .ok_or(CharacterError::InvalidGame(GameError::NoActiveGame))?;
                let prefix = format!("{from}{to}");
                let with_promotion = format!("{prefix}{promotion}");
                let legal = view
                    .view
                    .legal_uci
                    .iter()
                    .find(|uci| **uci == prefix || **uci == with_promotion)
                    .ok_or(CharacterError::InvalidGame(GameError::Invalid(
                        "illegal chess move",
                    )))?;
                ChessUserCommand::Move(legal.clone())
            }
            ChessAction::Close => ChessUserCommand::Close,
        };
        let receipt = character
            .game_with_expectation(UserGameCommand::Chess(command), expected)
            .await?
            .receipt;
        if let (Some(game), Some(expected)) = (&receipt.chess, receipt.key)
            && game.auto_engine
            && !game.player_turn()
            && game.view.result == ChessResult::Ongoing
            && let Some(uci) = basic_reply(game)
        {
            return Ok(character
                .game_with_expectation(
                    UserGameCommand::Chess(ChessUserCommand::EngineMove {
                        expected,
                        uci: uci.to_owned(),
                    }),
                    GameExpectation::Position(receipt.position()),
                )
                .await?
                .receipt);
        }
        Ok(receipt)
    }
}
