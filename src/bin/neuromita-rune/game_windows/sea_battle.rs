use super::super::theme::*;
use super::{GameWindow, Intent, button, sk};
use neuromita::character::character_definition;
use neuromita::games::{
    GameProjection, UserGameCommand,
    seabattle::{Coordinate, Orientation, Phase, Side},
};
use neuromita::localization::i18n;
use rune::{El, col, el, row};

fn board(s: &GameWindow, game: &GameProjection, own: bool, ready: bool) -> El {
    let ui = s.sea_battle();
    let cells = if own {
        &game.own_board
    } else {
        &game.opponent_board
    };
    let title = if own {
        s.t(i18n("rune.sea-battle.your-board", "Ваше поле"))
    } else {
        s.t(i18n("rune.sea-battle.mita-s-board", "Поле Миты"))
    };
    let key = if own { "own" } else { "opponent" };
    let mut grid = col()
        .gap(2.0)
        .child(
            row()
                .gap(2.0)
                .child(el().size(22.0, 22.0))
                .children(('A'..='J').map(|letter| {
                    el().size(28.0, 22.0).center().child(label(
                        letter.to_string(),
                        11.0,
                        500.0,
                        MUTED,
                    ))
                })),
        );
    for (y, line) in cells.iter().enumerate() {
        let mut r = row()
            .gap(2.0)
            .child(el().size(22.0, 28.0).center().child(label(
                (y + 1).to_string(),
                11.0,
                500.0,
                MUTED,
            )));
        for (x, cell) in line.chars().enumerate() {
            let Some(coord) = Coordinate::new(x as u8, y as u8) else {
                continue;
            };
            let (fill, mark) = match cell {
                'S' => ("#586683", ""),
                'H' => ("#974B6C", "×"),
                'X' => ("#703347", "×"),
                'M' => (CONTROL, "·"),
                _ => ("#242B42", ""),
            };
            let active = ready
                && cell == '.'
                && if own {
                    game.phase == Phase::Placement && game.remaining.contains(&ui.length)
                } else {
                    game.phase == Phase::Battle && game.your_turn
                };
            let command = if own {
                UserGameCommand::PlaceShip {
                    coord,
                    length: ui.length,
                    orientation: ui.orientation,
                }
            } else {
                UserGameCommand::Fire { coord }
            };
            let name = format!("{title} {coord} {cell}");
            let revision = s.publication.revision;
            let tile = el()
                .key(format!("sea-{key}-{coord}"))
                .size(28.0, 28.0)
                .radius(3.0)
                .fill(c(fill))
                .border(1.0, c(BORDER))
                .center()
                .label(&name)
                .child(label(mark, 15.0, 700.0, TEXT));
            r = r.child(if active {
                rune_kit::headless::Button::new(tile.hover_fill(c(ACCENT_SOFT)).focus_ring(
                    2.0,
                    1.0,
                    c(ACCENT_HOVER),
                ))
                .label(name)
                .on_press(move |s: &mut GameWindow| {
                    s.send_at(revision, Intent::Sea(command.clone()))
                })
                .build()
            } else {
                tile
            });
        }
        grid = grid.child(r);
    }
    col()
        .key(format!("sea-board-{key}"))
        .gap(6.0)
        .child(sk::ink(title))
        .child(grid)
}

pub(super) fn view(s: &GameWindow) -> El {
    let ui = s.sea_battle();
    let revision = s.publication.revision;
    let ready = s.policy().ready && !ui.window().busy() && ui.window().snapshot().is_some();
    let mut body = col().key("sea-battle-panel").w_full().gap(10.0);
    if let Some(id) = ui.window().character() {
        body = body.child(
            sk::value_row(
                s.t(i18n("rune.sea-battle.character", "Персонаж")),
                s.t(character_definition(id).name),
            )
            .key("sea-character"),
        );
    }
    if !s.policy().start && s.policy().ready {
        body = body.child(
            sk::hint(s.t(i18n(
                "rune.sea-battle.new-matches-are-blocked-by",
                "Новые партии запрещены настройками игр.",
            )))
            .key("sea-policy"),
        );
    }
    if ui.window().busy() {
        body = body.child(
            sk::hint(s.t(i18n(
                "rune.sea-battle.waiting-for-game-owner",
                "Ожидание владельца игры…",
            )))
            .key("sea-pending"),
        );
    }
    if let Some(error) = ui.window().error() {
        body = body.child(label(error, 12.0, 400.0, DANGER).wrap().key("sea-error"));
    }
    let Some(view) = ui.window().snapshot() else {
        return body;
    };
    let Some(game) = &view.sea_battle else {
        if view.position.key.is_some() {
            return body.child(
                sk::hint(s.t(i18n(
                    "rune.sea-battle.close-this-character-s-chess",
                    "Сначала завершите шахматную партию этого персонажа.",
                )))
                .key("sea-blocked-by-chess"),
            );
        }
        return body
            .child(
                row()
                    .key("sea-auto-row")
                    .w_full()
                    .items_center()
                    .gap(8.0)
                    .child(
                        sk::ink(s.t(i18n(
                            "rune.sea-battle.automatically-request-mita-s-turn",
                            "Автоматический ход Миты",
                        )))
                        .grow(1.0)
                        .wrap(),
                    )
                    .child(sk::switch_for(
                        "sea-auto",
                        s.t(i18n(
                            "rune.sea-battle.automatically-request-mita-s-turn",
                            "Автоматический ход Миты",
                        )),
                        ui.auto_reactions,
                        ready,
                        move |s: &mut GameWindow| s.send_at(revision, Intent::Auto),
                    )),
            )
            .child(button(
                s,
                "sea-start",
                s.t(i18n("rune.sea-battle.new-match", "Новая партия")),
                ready && s.policy().start,
                |s| {
                    Intent::Sea(UserGameCommand::Start {
                        auto_reactions: s.sea_battle().auto_reactions,
                    })
                },
            ));
    };
    let status = match game.phase {
        Phase::Placement => s.t(i18n(
            "rune.sea-battle.ship-placement",
            "Расстановка кораблей",
        )),
        Phase::Battle if game.your_turn => s.t(i18n("rune.sea-battle.your-turn", "Ваш ход")),
        Phase::Battle => s.t(i18n("rune.sea-battle.mita-s-turn", "Ход Миты")),
        Phase::GameOver if game.winner == Some(Side::Player) => {
            s.t(i18n("rune.sea-battle.you-won", "Вы выиграли"))
        }
        Phase::GameOver => s.t(i18n("rune.sea-battle.mita-won", "Мита выиграла")),
    };
    body = body.child(sk::status_pill(
        "sea-phase",
        status,
        if game.your_turn { SUCCESS } else { MUTED },
    ));
    if let Some(status) = &game.status {
        body = body.child(sk::hint(status).key("sea-status"));
    }
    body = body.child(
        row()
            .key("sea-boards")
            .w_full()
            .gap(20.0)
            .justify_center()
            .scroll_x()
            .child(board(s, game, true, ready))
            .child(board(s, game, false, ready)),
    );
    if game.phase == Phase::Placement && !game.remaining.is_empty() {
        body = body
            .child(
                sk::ink(s.t(i18n("rune.sea-battle.your-ships", "Ваши корабли")))
                    .key("sea-ships-heading"),
            )
            .child(
                row()
                    .key("sea-lengths")
                    .gap(6.0)
                    .children((1..=4u8).rev().map(|length| {
                        let count = game.remaining.iter().filter(|v| **v == length).count();
                        sk::button_enabled(
                            &format!("sea-length-{length}"),
                            format!("{length} × {count}"),
                            None,
                            ui.length == length,
                            ready && count > 0,
                            std::convert::identity,
                        )
                        .on_press(move |s: &mut GameWindow| {
                            s.send_at(revision, Intent::Length(length))
                        })
                        .build()
                    })),
            )
            .child(
                row().key("sea-orientations").gap(6.0).children(
                    [
                        (
                            Orientation::Horizontal,
                            "H",
                            s.t(i18n("rune.sea-battle.horizontal", "Горизонтально")),
                        ),
                        (
                            Orientation::Vertical,
                            "V",
                            s.t(i18n("rune.sea-battle.vertical", "Вертикально")),
                        ),
                    ]
                    .into_iter()
                    .map(|(orientation, key, title)| {
                        sk::button_enabled(
                            &format!("sea-orientation-{key}"),
                            title,
                            None,
                            ui.orientation == orientation,
                            ready,
                            std::convert::identity,
                        )
                        .on_press(move |s: &mut GameWindow| {
                            s.send_at(revision, Intent::Orientation(orientation))
                        })
                        .build()
                    }),
                ),
            )
            .child(button(
                s,
                "sea-random",
                s.t(i18n(
                    "rune.sea-battle.random-placement",
                    "Случайная расстановка",
                )),
                ready,
                |_| {
                    Intent::Sea(UserGameCommand::PlaceFleetRandomly {
                        seed: uuid::Uuid::new_v4().as_u128() as u64,
                    })
                },
            ));
    }
    let next_auto = !game.auto_reactions;
    let manual = game.phase == Phase::Placement && game.remaining.is_empty()
        || game.phase == Phase::Battle && !game.your_turn;
    body.child(
        row()
            .key("sea-auto-row")
            .w_full()
            .gap(8.0)
            .items_center()
            .child(
                sk::ink(s.t(i18n(
                    "rune.sea-battle.automatically-request-mita-s-turn",
                    "Автоматический ход Миты",
                )))
                .grow(1.0)
                .wrap(),
            )
            .child(sk::switch_for(
                "sea-auto",
                s.t(i18n(
                    "rune.sea-battle.automatically-request-mita-s-turn",
                    "Автоматический ход Миты",
                )),
                game.auto_reactions,
                ready && game.phase != Phase::GameOver,
                move |s: &mut GameWindow| {
                    s.send_at(
                        revision,
                        Intent::Sea(UserGameCommand::SetAutoReactions(next_auto)),
                    )
                },
            )),
    )
    .child(
        row()
            .key("sea-actions")
            .gap(8.0)
            .children(manual.then(|| {
                button(
                    s,
                    "sea-request-mita",
                    s.t(i18n("rune.sea-battle.mita-your-move", "Ходи, Мита")),
                    ready,
                    |_| Intent::Sea(UserGameCommand::RequestMitaTurn),
                )
            }))
            .child(button(
                s,
                "sea-close",
                s.t(i18n("rune.sea-battle.close-match", "Завершить партию")),
                ready,
                |_| Intent::Sea(UserGameCommand::Close),
            )),
    )
}
