use super::super::theme::*;
use super::{GameWindow, Intent, button, local, note, sk};
use neuromita::character::character_definition;
use neuromita::games::{
    GameProjection, UserGameCommand,
    seabattle::{Coordinate, Orientation, Phase, Side},
};
use rune::{El, col, el, row};

fn board(s: &GameWindow, game: &GameProjection, own: bool, ready: bool) -> El {
    let ui = s.sea_battle();
    let cells = if own {
        &game.own_board
    } else {
        &game.opponent_board
    };
    let title = if own {
        local(s, "Ваше поле", "Your board")
    } else {
        local(s, "Поле Миты", "Mita's board")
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
                local(s, "Персонаж", "Character"),
                s.t(character_definition(id).name),
            )
            .key("sea-character"),
        );
    }
    if !s.policy().start && s.policy().ready {
        body = body.child(
            note(
                s,
                "Новые партии запрещены настройками игр.",
                "New matches are blocked by game settings.",
            )
            .key("sea-policy"),
        );
    }
    if ui.window().busy() {
        body = body.child(
            note(s, "Ожидание владельца игры…", "Waiting for game owner…").key("sea-pending"),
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
                note(
                    s,
                    "Сначала завершите шахматную партию этого персонажа.",
                    "Close this character's chess match first.",
                )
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
                        sk::ink(local(
                            s,
                            "Автоматический ход Миты",
                            "Automatically request Mita's turn",
                        ))
                        .grow(1.0)
                        .wrap(),
                    )
                    .child(sk::switch_for(
                        "sea-auto",
                        local(
                            s,
                            "Автоматический ход Миты",
                            "Automatically request Mita's turn",
                        ),
                        ui.auto_reactions,
                        ready,
                        move |s: &mut GameWindow| s.send_at(revision, Intent::Auto),
                    )),
            )
            .child(button(
                s,
                "sea-start",
                local(s, "Новая партия", "New match"),
                ready && s.policy().start,
                |s| {
                    Intent::Sea(UserGameCommand::Start {
                        auto_reactions: s.sea_battle().auto_reactions,
                    })
                },
            ));
    };
    let status = match game.phase {
        Phase::Placement => local(s, "Расстановка кораблей", "Ship placement"),
        Phase::Battle if game.your_turn => local(s, "Ваш ход", "Your turn"),
        Phase::Battle => local(s, "Ход Миты", "Mita's turn"),
        Phase::GameOver if game.winner == Some(Side::Player) => local(s, "Вы выиграли", "You won"),
        Phase::GameOver => local(s, "Мита выиграла", "Mita won"),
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
            .child(sk::ink(local(s, "Ваши корабли", "Your ships")).key("sea-ships-heading"))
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
                        (Orientation::Horizontal, "H", "Горизонтально", "Horizontal"),
                        (Orientation::Vertical, "V", "Вертикально", "Vertical"),
                    ]
                    .into_iter()
                    .map(|(orientation, key, ru, en)| {
                        sk::button_enabled(
                            &format!("sea-orientation-{key}"),
                            local(s, ru, en),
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
                local(s, "Случайная расстановка", "Random placement"),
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
                sk::ink(local(
                    s,
                    "Автоматический ход Миты",
                    "Automatically request Mita's turn",
                ))
                .grow(1.0)
                .wrap(),
            )
            .child(sk::switch_for(
                "sea-auto",
                local(
                    s,
                    "Автоматический ход Миты",
                    "Automatically request Mita's turn",
                ),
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
                    local(s, "Ходи, Мита", "Mita, your move"),
                    ready,
                    |_| Intent::Sea(UserGameCommand::RequestMitaTurn),
                )
            }))
            .child(button(
                s,
                "sea-close",
                local(s, "Завершить партию", "Close match"),
                ready,
                |_| Intent::Sea(UserGameCommand::Close),
            )),
    )
}
