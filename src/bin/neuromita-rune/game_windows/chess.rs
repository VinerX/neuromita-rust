use super::super::theme::*;
use super::{GameWindow, Intent, button, sk};
use neuromita::{
    character::character_definition,
    games::chess::{ChessDifficulty, ChessResult, ChessSide},
    localization::i18n,
    presentation::ChessAction,
};
use rune::{El, col, el, row};

pub(super) fn view(s: &GameWindow) -> El {
    let u = s.chess();
    let revision = s.publication.revision;
    let ready = s.policy().ready && !u.window().busy() && u.window().snapshot().is_some();
    let blocked = u
        .window()
        .snapshot()
        .is_some_and(|view| view.sea_battle.is_some());
    let mut body = col().key("chess-panel").w_full().gap(10.0);
    if let Some(id) = u.window().character() {
        body = body
            .child(
                sk::value_row(
                    s.t(i18n("rune.chess.character", "Персонаж")),
                    s.t(character_definition(id).name),
                )
                .key("chess-character"),
            )
            .child(
                row().key("chess-side").gap(8.0).children(
                    [
                        (true, i18n("chess.white", "Белые")),
                        (false, i18n("chess.black", "Чёрные")),
                    ]
                    .into_iter()
                    .map(|(white, title)| {
                        sk::button_enabled(
                            &format!("game-chess-{white}"),
                            s.t(title),
                            None,
                            u.white == white,
                            ready,
                            std::convert::identity,
                        )
                        .on_press(move |s: &mut GameWindow| {
                            s.send_at(revision, Intent::White(white))
                        })
                        .build()
                    }),
                ),
            )
            .child(
                row().key("chess-difficulty").gap(8.0).children(
                    [
                        (ChessDifficulty::Easy, i18n("chess.easy", "Легко")),
                        (ChessDifficulty::Medium, i18n("chess.medium", "Средне")),
                        (ChessDifficulty::Hard, i18n("chess.hard", "Сложно")),
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (difficulty, title))| {
                        sk::button_enabled(
                            &format!("game-chess-difficulty-{i}"),
                            s.t(title),
                            None,
                            u.difficulty == difficulty,
                            ready,
                            std::convert::identity,
                        )
                        .on_press(move |s: &mut GameWindow| {
                            s.send_at(revision, Intent::Difficulty(difficulty))
                        })
                        .build()
                    }),
                ),
            )
            .child(
                row()
                    .key("chess-actions")
                    .gap(8.0)
                    .child(button(
                        s,
                        "game-chess-new",
                        s.t(i18n("chess.new", "Новая партия")),
                        ready && s.policy().start && !blocked,
                        |s| {
                            Intent::Chess(ChessAction::Start {
                                player_white: s.chess().white,
                                difficulty: s.chess().difficulty,
                            })
                        },
                    ))
                    .children(u.game().is_some().then(|| {
                        button(
                            s,
                            "game-chess-close",
                            s.t(i18n("chess.close", "Завершить")),
                            ready,
                            |_| Intent::Chess(ChessAction::Close),
                        )
                    })),
            );
    }
    if !s.policy().start && s.policy().ready {
        body = body.child(
            sk::hint(s.t(i18n(
                "rune.chess.new-matches-are-blocked-by",
                "Новые партии запрещены настройками игр.",
            )))
            .key("chess-policy"),
        );
    }
    if blocked {
        body = body.child(
            sk::hint(s.t(i18n(
                "rune.chess.close-this-character-s-sea",
                "Сначала завершите партию в морской бой этого персонажа.",
            )))
            .key("chess-blocked-by-sea"),
        );
    }
    if u.window().busy() {
        body = body.child(
            sk::hint(s.t(i18n(
                "rune.chess.waiting-for-game-owner",
                "Ожидание владельца игры…",
            )))
            .key("chess-pending"),
        );
    }
    if let Some(e) = u.window().error() {
        body = body.child(label(e, 12.0, 400.0, DANGER).wrap().key("chess-error"));
    }
    if let Some(g) = u.game() {
        let status = match g.view.result {
            ChessResult::Ongoing if g.player_turn() => s.t(i18n("chess.player-turn", "Ваш ход")),
            ChessResult::Ongoing => s.t(i18n("chess.engine-turn", "Ход Миты")),
            ChessResult::Checkmate { winner } if (winner == ChessSide::White) == g.player_white => {
                s.t(i18n("chess.win", "Мат. Вы выиграли."))
            }
            ChessResult::Checkmate { .. } => s.t(i18n("chess.loss", "Мат. Мита выиграла.")),
            ChessResult::Draw(_) => s.t(i18n("chess.draw", "Ничья")),
        };
        body = body.child(sk::ink(status).key("chess-status"));
        let mut cells = col().gap(0.0);
        for y in 0..8 {
            let mut line = row().gap(0.0);
            for x in 0..8 {
                let (file, rank) = if g.player_white {
                    (x, y)
                } else {
                    (7 - x, 7 - y)
                };
                let square = format!("{}{}", char::from(b'a' + file as u8), 8 - rank);
                let p = g.view.board[rank].as_bytes()[file] as char;
                let piece = match p {
                    'K' => "♔",
                    'Q' => "♕",
                    'R' => "♖",
                    'B' => "♗",
                    'N' => "♘",
                    'P' => "♙",
                    'k' => "♚",
                    'q' => "♛",
                    'r' => "♜",
                    'b' => "♝",
                    'n' => "♞",
                    'p' => "♟",
                    _ => "",
                };
                let selected = u.selected.as_ref() == Some(&square);
                let legal = u.selected.as_ref().is_some_and(|from| {
                    g.view
                        .legal_uci
                        .iter()
                        .any(|m| m.starts_with(&format!("{from}{square}")))
                });
                let active = ready && g.player_turn() && g.view.result == ChessResult::Ongoing;
                let title = format!("{square} {piece}");
                let revision = s.publication.revision;
                let tile = el()
                    .key(format!("game-square-{square}"))
                    .label(&title)
                    .size(48.0, 48.0)
                    .center()
                    .fill(c(if selected {
                        ACCENT
                    } else if legal {
                        "#8E657B"
                    } else if (file + rank) % 2 == 1 {
                        "#49415E"
                    } else {
                        "#D0B9CB"
                    }))
                    .child(label(
                        piece,
                        28.0,
                        400.0,
                        if selected || (file + rank) % 2 == 1 {
                            "#FFFFFF"
                        } else {
                            "#171320"
                        },
                    ));
                line = line.child(if active {
                    rune_kit::headless::Button::new(tile.focus_ring(2.0, 1.0, c(ACCENT_HOVER)))
                        .label(title)
                        .on_press(move |s: &mut GameWindow| {
                            s.send_at(revision, Intent::Square(square.clone()))
                        })
                        .build()
                } else {
                    tile
                });
            }
            cells = cells.child(line);
        }
        body = body
            .child(
                row()
                    .key("chess-board")
                    .w_full()
                    .justify_center()
                    .child(cells),
            )
            .child(
                row()
                    .key("chess-promotion")
                    .gap(8.0)
                    .items_center()
                    .child(sk::ink(s.t(i18n("chess.promotion", "Превращение пешки"))))
                    .children(["q", "r", "b", "n"].into_iter().map(|p| {
                        sk::button_enabled(
                            &format!("game-promotion-{p}"),
                            p.to_uppercase(),
                            None,
                            u.promotion == p,
                            ready,
                            std::convert::identity,
                        )
                        .on_press(move |s: &mut GameWindow| {
                            s.send_at(revision, Intent::Promotion(p.into()))
                        })
                        .build()
                    })),
            )
            .child(
                sk::hint(
                    g.view
                        .history
                        .iter()
                        .rev()
                        .take(16)
                        .rev()
                        .map(|m| m.san.as_str())
                        .collect::<Vec<_>>()
                        .join("  "),
                )
                .key("chess-history"),
            );
    }
    body
}
