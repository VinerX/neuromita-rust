use super::super::{
    components::{button, header},
    log_state::{self, Column, Order, Scope},
    resource_state::LogsIntent,
    settings_kit as sk,
    state::{Page, State},
    theme::*,
};
use neuromita::localization::i18n;
use rune::{El, TextStyle, col, row};

fn cell(column: Column, content: El) -> El {
    let slot = col().min_w(0.0).px(5.0).child(content);
    match column {
        Column::Time => slot.w(150.0),
        Column::Level => slot.w(102.0),
        Column::System => slot.w(0.0).grow(1.25),
        Column::Provider => slot.w(0.0).grow(1.05),
        Column::Model => slot.w(0.0).grow(1.55),
        Column::Event => slot.w(0.0).grow(2.6),
    }
}

fn columns(s: &State, u: &super::super::resource_state::LogsRead<'_>, layer: &mut Vec<El>) -> El {
    let binding = u.binding;
    let mut header = row()
        .w_full()
        .items_center()
        .fill(c(CONTROL))
        .py(5.0)
        .px(6.0);
    let mut filters = row()
        .w_full()
        .items_center()
        .px(6.0)
        .py(6.0)
        .fill(c(PANEL_DARK));
    for column in Column::ALL {
        let title = s.t(match column {
            Column::Time => i18n("rune.logs.col.time", "Дата и время"),
            Column::Level => i18n("rune.logs.col.level", "Уровень"),
            Column::System => i18n("rune.logs.col.system", "Подсистема"),
            Column::Provider => i18n("rune.logs.col.provider", "Провайдер"),
            Column::Model => i18n("rune.logs.col.model", "Модель"),
            Column::Event => i18n("rune.logs.col.event", "Событие"),
        });
        let active = u.sort.filter(|(key, _)| *key == column);
        let mut visual = row()
            .key(format!("logs-sort-{column:?}"))
            .w_full()
            .h(28.0)
            .items_center()
            .gap(4.0)
            .radius(4.0)
            .hover_fill(c(ACCENT_SOFT))
            .child(
                label(
                    &title,
                    12.0,
                    650.0,
                    if active.is_some() { TEXT } else { MUTED },
                )
                .truncate()
                .help(title.clone()),
            );
        if let Some((_, desc)) = active {
            visual = visual.child(sk::glyph(
                if desc { '\u{f063}' } else { '\u{f062}' },
                10.0,
                TEXT,
            ));
        }
        let sort = rune_kit::headless::Button::new(visual)
            .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                s.logs_intent(binding, LogsIntent::Sort(column), tx)
            })
            .build();
        header = header.child(cell(column, sort));
        if column == Column::Level {
            const LEVELS: [&str; 5] = ["ERROR", "WARN", "INFO", "DEBUG", "TRACE"];
            let key = "logs-filter-Level";
            let current = u.filters[column as usize].text.as_str();
            let all = s.t(i18n("rune.logs.level_all", "Все"));
            let caption = if current.is_empty() {
                all.clone()
            } else {
                current.to_owned()
            };
            let options = std::iter::once(rune_kit::headless::SelectOption::new("all", all))
                .chain(LEVELS.map(|v| rune_kit::headless::SelectOption::new(v, v)));
            let open = u.level_open;
            let select = sk::form_select(
                key,
                sk::field_trigger(s, key, caption.clone(), None)
                    .h(30.0)
                    .px(7.0),
                title,
                Some(if current.is_empty() { "all" } else { current }),
                options,
                true,
                145.0,
            )
            .current_label(Some(caption))
            .open(open)
            .on_toggle_tx(move |s: &mut State, tx: &mut rune::Tx| {
                s.logs_intent(binding, LogsIntent::LevelMenu(!open), tx)
            })
            .on_close_tx(move |s: &mut State, tx: &mut rune::Tx| {
                s.logs_intent(binding, LogsIntent::LevelMenu(false), tx)
            })
            .on_choose(move |s: &mut State, value, tx| {
                if let Some(level) = LEVELS.into_iter().find(|level| *level == value) {
                    s.logs_intent(binding, LogsIntent::Level(level), tx);
                } else if value == "all" {
                    s.logs_intent(binding, LogsIntent::Level(""), tx);
                }
            });
            filters = filters.child(cell(column, select.build(layer)));
            continue;
        }
        let input = rune_kit::TextInput::new(&u.filters[column as usize])
            .label(title)
            .placeholder(s.t(i18n("rune.logs.col.filter", "Отбор")))
            .width(None)
            .height(30.0)
            .text_style(TextStyle::new(12.0, 400.0))
            .on_edit_opt(move |s: &mut State| s.log_filter_at(binding, column))
            .on_change(move |s: &mut State, tx: &mut rune::Tx| {
                s.logs_intent(binding, LogsIntent::Search, tx)
            })
            .build(&sk::form_kit())
            .key(format!("logs-filter-{column:?}"));
        filters = filters.child(cell(column, input));
    }
    col()
        .key("logs-columns")
        .w_full()
        .child(header)
        .child(filters)
}

fn table_row(s: &State, index: usize) -> El {
    let Some(entry) = s.log_row(index) else {
        return rune::el();
    };
    let mut line = row()
        .w_full()
        .items_center()
        .min_h(38.0)
        .py(7.0)
        .px(6.0)
        .fill(c(if index.is_multiple_of(2) {
            PANEL
        } else {
            PANEL_DARK
        }))
        .hover_fill(c(CONTROL));
    for column in Column::ALL {
        let value = entry.cell(column);
        let view = match column {
            _ if value.is_empty() => label("—", 12.0, 400.0, SUBTLE),
            Column::Level => {
                let color = match value {
                    "ERROR" => DANGER,
                    "WARN" => "#FFC66B",
                    "INFO" => SUCCESS,
                    _ => MUTED,
                };
                row()
                    .items_center()
                    .gap(6.0)
                    .child(rune::el().size(6.0, 6.0).radius(3.0).fill(c(color)))
                    .child(label(value, 11.5, 700.0, color))
            }
            Column::Event => label(value, 13.0, 450.0, TEXT).wrap().selectable(true),
            _ => label(
                value,
                12.0,
                450.0,
                if column == Column::Time { MUTED } else { TEXT },
            )
            .truncate()
            .help(value.to_owned()),
        };
        line = line.child(cell(column, view));
    }
    line
}

fn journal(s: &State, u: &super::super::resource_state::LogsRead<'_>) -> El {
    let tail = s.logs_document().line(u.shown - 1).map(|l| l.seq());
    let list = col()
        .w_full()
        .key("logs-rows")
        .virtual_rows(
            u.shown,
            38.0,
            |s: &State, i| {
                let seq = s.logs_document().line(i).map_or(i as u64, |l| l.seq());
                format!("l-{seq}").into()
            },
            table_row,
        )
        .virtual_rows_version((u.document_epoch, u.revision, u.shown, tail));
    col()
        .key(format!("logs-document-{}-{}", u.document_epoch, u.revision))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(
            col()
                .key("scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(rune::ScrollSpec {
                    stick_bottom: u.order == Order::Chronological && u.sort.is_none(),
                })
                .child(list),
        )
}

fn background(s: &State, binding: super::super::resource_state::LogsBinding) -> Option<El> {
    use super::super::state::activity::Activity;
    let active = s.activities();
    if active.iter().all(Option::is_none) {
        return None;
    }
    let heading = s.t(i18n("rune.logs.jobs.title", "Фоновые задачи"));
    let mut list = row()
        .key("logs-jobs")
        .w_full()
        .items_center()
        .flex_wrap()
        .gap(8.0)
        .child(label(heading, 13.0, 650.0, MUTED));
    for activity in active.into_iter().flatten() {
        let (key, caption) = match activity {
            Activity::Model => (
                "logs-job-model",
                i18n("rune.logs.jobs.model", "Модели и голоса"),
            ),
            Activity::Update => (
                "logs-job-update",
                i18n("rune.logs.jobs.update", "Обновление приложения"),
            ),
            Activity::Beats => (
                "logs-job-beats",
                i18n("rune.logs.jobs.beats", "Индексация музыки"),
            ),
            Activity::StoppingBeats => (
                "logs-job-beats-stop",
                i18n("rune.logs.jobs.beats-stop", "Отмена индексации…"),
            ),
            Activity::Export => (
                "logs-job-export",
                i18n("rune.logs.jobs.export", "Экспорт данных"),
            ),
            Activity::Profile => (
                "logs-job-profile",
                i18n("rune.logs.jobs.profile", "Перенос настроек"),
            ),
        };
        list = list.child(
            button(key, s.t(caption), std::convert::identity)
                .disabled(!s.can_open_activity(activity))
                .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                    s.logs_intent(binding, LogsIntent::Activity(activity), tx)
                })
                .build(),
        );
    }
    Some(list)
}

pub fn view(s: &State) -> El {
    let Some(u) = s.logs_read() else {
        return rune::el();
    };
    let binding = u.binding;
    let search_label = s.t(i18n("rune.logs.filter", "Поиск по журналу"));
    let search = rune_kit::TextInput::new(u.search)
        .label(search_label.clone())
        .placeholder(search_label)
        .width(None)
        .height(38.0)
        .text_style(TextStyle::new(13.0, 400.0))
        .leading_icon(&rune_kit::glyphs::SEARCH)
        .on_edit_opt(move |s: &mut State| s.log_search_at(binding))
        .on_change(move |s: &mut State, tx: &mut rune::Tx| {
            s.logs_intent(binding, LogsIntent::Search, tx)
        })
        .build(&sk::form_kit())
        .key("logs-search");
    let filter_bar = row()
        .key("logs-filters")
        .w_full()
        .items_center()
        .flex_wrap()
        .gap(8.0)
        .child(col().grow(1.0).min_w(180.0).child(search))
        .child(
            button(
                "logs-scope",
                s.t(match u.scope {
                    Scope::All => i18n("rune.logs.scope_all", "Все источники"),
                    Scope::Requests => i18n("rune.logs.scope_requests", "Запросы к модели"),
                    Scope::Services => i18n("rune.logs.scope_services", "Службы и запуск"),
                }),
                std::convert::identity,
            )
            .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                s.logs_intent(binding, LogsIntent::Scope, tx)
            })
            .build(),
        )
        .child(
            button(
                "logs-order",
                s.t(match u.order {
                    _ if !u.technical && u.sort.is_some() => {
                        i18n("rune.logs.sort_column", "По колонке")
                    }
                    Order::Chronological => i18n("rune.logs.sort_oldest", "Сначала старые"),
                    Order::Newest => i18n("rune.logs.sort_newest", "Сначала новые"),
                    Order::IssuesFirst => i18n("rune.logs.sort_issues", "Сначала ошибки"),
                }),
                std::convert::identity,
            )
            .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                s.logs_intent(binding, LogsIntent::Order, tx)
            })
            .build(),
        )
        .child(
            button(
                "logs-reset",
                s.t(i18n("rune.logs.clear", "Сбросить")),
                std::convert::identity,
            )
            .disabled(!u.issues_only && !u.filtered && u.search.text.is_empty())
            .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                s.logs_intent(binding, LogsIntent::ResetQuery, tx)
            })
            .build(),
        );
    let top = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .flex_wrap()
        .child(
            header(
                s,
                Page::Logs,
                s.t(i18n(
                    "rune.library.logs.subtitle",
                    "Живой журнал текущего сеанса · до 500 строк · каждые 2 с",
                )),
            )
            .grow(1.0)
            .min_w(0.0),
        )
        .child(
            button(
                "logs-refresh",
                s.t(i18n("rune.refresh", "Обновить")),
                std::convert::identity,
            )
            .disabled(u.loading || u.path.is_none())
            .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                s.logs_intent(binding, LogsIntent::Refresh, tx)
            })
            .build(),
        )
        .child(
            button(
                "logs-copy",
                s.t(i18n("rune.diagnostics.copy", "Копировать")),
                std::convert::identity,
            )
            .disabled(u.error.is_some() || u.empty)
            .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                s.logs_intent(binding, LogsIntent::Copy, tx)
            })
            .build(),
        )
        .child(
            button(
                "logs-sandbox-debug",
                s.t(i18n("rune.library.logs.diagnostics", "Диагностика")),
                std::convert::identity,
            )
            .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                s.logs_intent(binding, LogsIntent::Diagnostics, tx)
            })
            .build(),
        )
        .child(
            button(
                "logs-folder",
                s.t(i18n("rune.library.logs.folder", "Папка логов")),
                std::convert::identity,
            )
            .disabled(u.path.and_then(|p| p.parent()).is_none())
            .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                s.logs_intent(binding, LogsIntent::OpenFolder, tx)
            })
            .build(),
        );
    let message = if u.error.is_some() {
        label(
            s.t(i18n("rune.logs.read_error", "Не удалось прочитать журнал.")),
            13.0,
            400.0,
            DANGER,
        )
        .wrap()
    } else if u.empty {
        body(if u.loading {
            s.t(i18n("rune.library.logs.reading", "Чтение журнала…"))
        } else if u.filtered && u.total > 0 {
            s.t(i18n(
                "rune.logs.no_match",
                "Нет записей по заданным условиям.",
            ))
        } else if u.issues_only {
            s.t(i18n("rune.logs.no_issues", "Ошибок и предупреждений нет."))
        } else {
            s.t(i18n(
                "rune.library.logs.empty",
                "В журнале пока нет записей.",
            ))
        })
    } else if !u.technical {
        journal(s, &u)
    } else {
        let k = kit();
        rune_kit::LogView::new(State::logs_document)
            .style(TextStyle::new(if u.technical { 12.0 } else { 13.5 }, 400.0))
            .palette(log_state::palette(&k))
            .plain()
            .wrap(true)
            .wrap_anywhere(true)
            .stick_bottom(u.order == Order::Chronological)
            .pad_x(0.0)
            .pad_y(0.0)
            .build(s, &k)
            .key(if u.revision == 0 {
                format!("logs-document-{}", u.document_epoch)
            } else {
                format!("logs-document-{}-{}", u.document_epoch, u.revision)
            })
    };
    let mut layer = Vec::new();
    let page = col()
        .key("page-logs")
        .w_full()
        .h_full()
        .padding(PAGE_PAD)
        .gap(16.0)
        .fill(c(BACKGROUND))
        .child(top)
        .children(background(s, binding))
        .child(
            row()
                .w_full()
                .items_center()
                .flex_wrap()
                .gap(12.0)
                .child(label(
                    s.t(if u.technical {
                        i18n("rune.logs.technical", "Технический журнал")
                    } else {
                        i18n("rune.logs.simple", "Понятный журнал")
                    }),
                    13.0,
                    650.0,
                    MUTED,
                ))
                .child(
                    button(
                        "logs-toggle",
                        s.t(if u.technical {
                            i18n("rune.logs.simple", "Понятный журнал")
                        } else {
                            i18n("rune.logs.technical", "Технический журнал")
                        }),
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                        s.logs_intent(binding, LogsIntent::Toggle, tx)
                    })
                    .build(),
                )
                .child(
                    button(
                        "logs-issues",
                        if u.issues_only {
                            s.t(i18n("rune.logs.show_all", "Показать все записи"))
                        } else {
                            format!(
                                "{} · {}",
                                s.t(i18n("rune.logs.issues", "Ошибки и предупреждения")),
                                u.issues
                            )
                        },
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                        s.logs_intent(binding, LogsIntent::ToggleIssues, tx)
                    })
                    .build(),
                )
                .child(label(
                    format!(
                        "{} {} / {}",
                        s.t(i18n("rune.logs.shown", "Показано")),
                        u.shown,
                        u.total
                    ),
                    12.0,
                    500.0,
                    MUTED,
                ))
                .children(u.failure.map(|failure| {
                    button(
                        "logs-inspect-http",
                        format!(
                            "{} · HTTP {}",
                            s.t(i18n("rune.logs.inspect_http", "Последний отказ в выборке")),
                            failure.status
                        ),
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                        s.logs_intent(binding, LogsIntent::InspectHttp(failure), tx)
                    })
                    .build()
                })),
        )
        .child(filter_bar)
        .children(u.folder_error.map(|_| {
            label(
                s.t(i18n("rune.logs.folder_error", "Не удалось открыть папку.")),
                13.0,
                400.0,
                DANGER,
            )
            .wrap()
        }))
        .child(
            panel()
                .key("logs-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .padding(if u.technical { 14.0 } else { 5.0 })
                .children((!u.technical).then(|| columns(s, &u, &mut layer)))
                .child(message),
        );
    rune_kit::root(page, layer)
}
