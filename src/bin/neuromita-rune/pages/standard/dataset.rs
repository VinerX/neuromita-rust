use super::super::super::theme::*;
use super::{El, State, button, col, local, note, row, sk};
use crate::desktop::components::scoped_combobox;
use crate::desktop::features::dataset::{BrowserChange, BrowserField};
use crate::desktop_common::contracts::dataset::{PAGE_SIZE, Query};
use neuromita::finetune::{ExportFormat, OutcomeFilter, Rating, RatingFilter};
use rune::{FileDialogOptions, ScrollSpec, el};
use rune_kit::{ComboboxOption, Dialog};

pub(super) fn view(s: &State) -> El {
    let scope = s.dataset_scope();
    let u = s.dataset();
    let ready = s.engine_live() && !u.busy();
    let mut body = col().w_full().gap(10.0).child(button(
        s,
        "dataset-refresh",
        local(s, "Обновить", "Refresh"),
        ready,
        move |s| {
            if s.dataset_admits(scope) {
                s.refresh_dataset()
            }
        },
    ));
    let Some(result) = u.view() else {
        return body.child(note(
            s,
            "Ожидание конфигурации сборщика…",
            "Waiting for collector configuration…",
        ));
    };
    let view = match result {
        Ok(v) => v,
        Err(e) => return body.child(label(e, 12.0, 400.0, DANGER).wrap()),
    };
    let draft = u.draft();
    let edit = ready && !draft.conflict;
    body=body.child(heading(local(s,"Конфигурация следующего запуска","Next-start configuration")))
        .child(note(s,"Запросы и ответы с метаданными сохраняются локально. Полный контекст может занимать значительное место.","Requests, responses and metadata are stored locally. Full context can occupy substantial disk space."))
        .child(note(s,"Сбор данных выключен по умолчанию. Чтобы применить изменения, перезапустите приложение.","Data collection is off by default. Restart the app to apply changes."))
        .child(row().w_full().items_center().child(sk::ink(local(s,"Собирать запросы и ответы","Collect requests and responses")).grow(1.0).wrap()).child(sk::switch_control("dataset-enable",local(s,"Сбор данных","Collect data"),draft.enabled,edit,move|s|s.toggle_dataset_draft(scope,false))))
        .child(row().w_full().gap(8.0).items_center().child(sk::line_edit_opt(&draft.directory,"dataset-directory","Dataset directory","".into(),edit,move|s:&mut State|s.dataset_draft_edit(scope,false)).grow(1.0).min_w(0.0))
            .child(sk::button_enabled("dataset-folder",local(s,"Выбрать папку","Choose folder"),None,false,edit&&!u.folder_pending(), std::convert::identity).on_press(move|s:&mut State,tx: &mut rune::Tx|if s.dataset_admits(scope){s.choose_dataset_folder(tx)}else{tx.live_only()}).build()))
        .child(row().w_full().items_center().gap(8.0).child(sk::ink(local(s,"Ограничить число записей","Limit stored records")).grow(1.0).wrap()).child(sk::switch_control("dataset-limit",local(s,"Лимит записей","Record limit"),draft.limited,edit,move|s|s.toggle_dataset_draft(scope,true))))
        .children(draft.limited.then(||sk::field_row(local(s,"Максимум записей","Maximum records"),sk::line_edit_opt(&draft.max_records,"dataset-max-records","Max records","10000".into(),edit,move|s:&mut State|s.dataset_draft_edit(scope,true)))))
        .children(draft.limited.then(||note(s,"При превышении лимита старые записи удаляются при сборе новых.","On exceeding the limit, older records are removed during collection.")))
        .children(draft.conflict.then(||label(local(s,"Конфигурация изменена извне. Сбросьте черновик.","Configuration changed externally. Reload the draft."),12.0,400.0,DANGER).wrap()))
        .children(draft.value().err().map(|e|label(e,12.0,400.0,DANGER).wrap()))
        .child(row().gap(8.0).child(button(s,"dataset-config-reset",local(s,"Сбросить","Reset"),ready&&(draft.dirty()||draft.conflict),move|s|s.reset_dataset_draft(scope))).child(sk::button_enabled("dataset-config-save",local(s,"Сохранить для перезапуска","Save for restart"),None,true,edit&&draft.dirty()&&draft.value().is_ok(), std::convert::identity).on_press(move|s:&mut State|if s.dataset_admits(scope){s.save_dataset()}).build()));
    body = body
        .child(divider())
        .child(heading(local(s, "Текущий сборщик", "Active collector")));
    let Some(v) = &view.active else {
        return body.child(note(
            s,
            "Сбор данных ещё не запущен. Сохраните настройки и перезапустите приложение.",
            "Data collection has not started. Save your settings and restart the app.",
        ));
    };
    body = body
        .child(sk::value_row(
            local(s, "Сбор данных", "Collection"),
            local(
                s,
                if v.enabled {
                    "Включён"
                } else {
                    "Выключен"
                },
                if v.enabled { "Enabled" } else { "Disabled" },
            ),
        ))
        .child(sk::value_row(
            local(s, "Папка", "Folder"),
            v.directory.display().to_string(),
        ))
        .child(sk::value_row(
            local(s, "Всего записей", "Total records"),
            v.stats.total.to_string(),
        ))
        .child(sk::value_row(
            local(s, "Оценено", "Rated"),
            v.stats.rated.to_string(),
        ))
        .child(sk::value_row(
            local(s, "В очереди", "Queued"),
            v.delivery.pending.to_string(),
        ));
    body = body.child(sk::operation_feedback(
        "dataset-delivery-feedback",
        v.delivery
            .last_error
            .as_ref()
            .map(|error| (error.to_string(), DANGER)),
    ));
    body = body.child(
        row().gap(8.0).child(
            sk::button_enabled(
                "dataset-browser-open",
                local(s, "Записи и экспорт…", "Records and export…"),
                Some('\u{f56e}'),
                true,
                ready,
                std::convert::identity,
            )
            .on_press(move |s: &mut State| {
                if s.dataset_admits(scope) {
                    s.open_dataset_browser()
                }
            })
            .build(),
        ),
    );
    if let Some(r) = u.export() {
        body = body.child(sk::hint(match r {
            Ok(r) => format!(
                "{}: {} · {}",
                local(s, "Экспортировано", "Exported"),
                r.written,
                r.output.display()
            ),
            Err(e) => e.clone(),
        }));
    }
    let clear = ready && !v.enabled && v.delivery.pending == 0 && v.stats.total > 0;
    if u.clear()
        && let Some(revision) = v.clear_revision.clone()
    {
        let directory = v.directory.clone();
        let total = v.stats.total;
        body = body.child(
            panel()
                .padding(12.0)
                .gap(8.0)
                .child(label(
                    format!(
                        "{}: {total}",
                        local(
                            s,
                            "Удалить все записи и оценки",
                            "Delete all records and ratings"
                        )
                    ),
                    13.0,
                    650.0,
                    DANGER,
                ))
                .child(
                    row()
                        .gap(8.0)
                        .child(button(
                            s,
                            "dataset-clear-cancel",
                            local(s, "Отмена", "Cancel"),
                            ready,
                            move |s| s.cancel_dataset_clear(scope),
                        ))
                        .child(
                            sk::button_enabled(
                                "dataset-clear-confirm",
                                local(s, "Удалить", "Delete"),
                                None,
                                true,
                                clear,
                                std::convert::identity,
                            )
                            .on_press(move |s: &mut State| {
                                if s.dataset_admits(scope) {
                                    s.confirm_dataset_clear(&directory, &revision)
                                }
                            })
                            .build(),
                        ),
                ),
        );
    } else {
        body = body.child(button(
            s,
            "dataset-clear",
            local(s, "Очистить набор данных", "Clear dataset"),
            clear,
            move |s| {
                if s.dataset_admits(scope) {
                    s.review_dataset_clear()
                }
            },
        ));
    }
    body.children((v.enabled || v.delivery.pending > 0).then(|| {
        note(
            s,
            "Чтобы очистить данные, сначала выключите сбор и перезапустите приложение.",
            "Before clearing data, turn off collection and restart the app.",
        )
    }))
}

fn change(s: &mut State, scope: u64, change: BrowserChange) {
    s.change_dataset_browser(scope, change);
}
fn group(title: String, body: El) -> El {
    col()
        .w_full()
        .gap(6.0)
        .padding(10.0)
        .radius(8.0)
        .border(1.0, c(SETTINGS_BORDER))
        .child(label(title, 12.0, 650.0, TEXT))
        .child(body)
}
fn choice_visual(key: &str, title: String, selected: bool) -> El {
    row()
        .key(key)
        .items_center()
        .gap(6.0)
        .child(
            el().size(16.0, 16.0)
                .radius(4.0)
                .center()
                .border(1.0, c(if selected { ACCENT_HOVER } else { MUTED }))
                .fill(c(if selected { ACCENT } else { SETTINGS_FIELD }))
                .children(selected.then(|| sk::glyph('\u{f00c}', 10.0, TEXT))),
        )
        .child(label(title, 11.0, 450.0, TEXT).wrap())
}
fn choice(
    key: &str,
    title: String,
    selected: bool,
    enabled: bool,
    action: impl Fn(&mut State) + 'static,
) -> El {
    rune_kit::headless::Checkbox::new(selected, choice_visual(key, title.clone(), selected))
        .label(title)
        .disabled(!enabled)
        .on_toggle(action)
        .build()
}
const FORMATS: [(ExportFormat, &str, &str, &str); 3] = [
    (
        ExportFormat::RawJsonl,
        "raw",
        "Сырой JSONL (метаданные)",
        "Raw JSONL (metadata)",
    ),
    (
        ExportFormat::ShareGpt,
        "sharegpt",
        "ShareGPT (Unsloth)",
        "ShareGPT (Unsloth)",
    ),
    (ExportFormat::ChatMl, "chatml", "ChatML", "ChatML"),
];
fn export_formats(s: &State, scope: u64, selected: ExportFormat, enabled: bool) -> El {
    use rune_kit::headless::{RadioGroup, RadioItem};
    RadioGroup::new("dataset-formats")
        .label(local(s, "Формат экспорта", "Export format"))
        .container(col().gap(6.0))
        .disabled(!enabled)
        .items(FORMATS.into_iter().map(|(format, key, ru, en)| {
            let title = local(s, ru, en);
            RadioItem::new(key, title.clone())
                .checked(selected == format)
                .visual(choice_visual(
                    &format!("dataset-format-{key}"),
                    title,
                    selected == format,
                ))
        }))
        .on_select(move |s: &mut State, i, _| {
            if let Some((format, ..)) = FORMATS.get(i) {
                change(s, scope, BrowserChange::Format(*format));
            }
        })
        .build()
}
pub(in crate::desktop) fn overlay(s: &State, layer: &mut Vec<El>) {
    let scope = s.dataset_scope();
    let Some(b) = s.dataset().browser() else {
        return;
    };
    let session = b.session;
    let ready = s.engine_live() && !s.dataset().busy();
    let Some(v) = s.dataset_active() else {
        let error = s
            .dataset()
            .view()
            .and_then(|r| r.as_ref().err())
            .cloned()
            .unwrap_or_else(|| local(s, "Сборщик недоступен", "Collector unavailable"));
        Dialog::new(
            "dataset-browser",
            local(s, "Данные дообучения", "Fine-tuning data"),
        )
        .open(true)
        .fit()
        .width(620.0)
        .on_close(move |s: &mut State| s.close_dataset_browser(session))
        .child(
            col()
                .padding(12.0)
                .gap(8.0)
                .child(label(error, 12.0, 400.0, DANGER).wrap())
                .child(button(
                    s,
                    "dataset-browser-retry",
                    local(s, "Обновить", "Refresh"),
                    ready,
                    move |s| {
                        if s.dataset_browser_admits(scope) {
                            s.apply_dataset_filters()
                        }
                    },
                )),
        )
        .build(&sk::form_kit(), layer);
        return;
    };
    let parsed = b.filters();
    let applied = parsed.as_ref().is_ok_and(|f| f == &v.query.filters);
    let edit = ready && b.delete.is_none() && b.preview.is_none();
    let usable = edit && applied;
    let dates = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(label(local(s, "С:", "From:"), 11.0, 500.0, MUTED))
        .child(
            sk::line_edit_opt(
                &b.start,
                "dataset-date-start",
                "UTC date",
                "YYYY-MM-DD".into(),
                edit,
                move |s: &mut State| s.dataset_browser_edit(scope, BrowserField::Start),
            )
            .grow(1.0)
            .min_w(0.0),
        )
        .child(label(local(s, "По:", "To:"), 11.0, 500.0, MUTED))
        .child(
            sk::line_edit_opt(
                &b.end,
                "dataset-date-end",
                "UTC date",
                "YYYY-MM-DD".into(),
                edit,
                move |s: &mut State| s.dataset_browser_edit(scope, BrowserField::End),
            )
            .grow(1.0)
            .min_w(0.0),
        );
    let chars = v
        .stats
        .by_character
        .keys()
        .chain(b.characters.iter())
        .cloned()
        .collect::<std::collections::BTreeSet<_>>();
    let char_list = col()
        .w_full()
        .gap(5.0)
        .padding(7.0)
        .h(80.0)
        .scroll(ScrollSpec::default())
        .radius(6.0)
        .fill(c(SETTINGS_FIELD))
        .children(chars.into_iter().enumerate().map(|(i, id)| {
            let title = format!(
                "{id}  ({})",
                v.stats.by_character.get(&id).copied().unwrap_or(0)
            );
            let selected = b.characters.contains(&id);
            choice(
                &format!("dataset-character-{i}"),
                title,
                selected,
                edit,
                move |s| change(s, scope, BrowserChange::ToggleCharacter(id.clone())),
            )
        }));
    let mut menus = Vec::new();
    let rating_options = [
        ComboboxOption::new("all", local(s, "Все записи", "All records")),
        ComboboxOption::new("nonnegative", local(s, "Без отрицательных", "No negatives")),
        ComboboxOption::new(
            "positive",
            local(s, "Только положительные", "Positive only"),
        ),
    ];
    let current = match b.rating {
        RatingFilter::All => "all",
        RatingFilter::NoNegative => "nonnegative",
        RatingFilter::PositiveOnly => "positive",
    };
    let shown = rating_options
        .iter()
        .find(|o| o.id == current)
        .unwrap()
        .label
        .clone();
    let rating = scoped_combobox::View {
        key: "dataset-rating",
        title: local(s, "Фильтр по рейтингу", "Rating filter"),
        search: local(s, "Поиск", "Search"),
        empty: local(s, "Нет вариантов", "No options"),
        current: Some(current.into()),
        options: rating_options.into_iter().collect(),
        trigger: sk::field_trigger(s, "dataset-rating-value", shown, None).w_full(),
        width: 300.0,
        max_height: 180.0,
        disabled: !edit,
        render_option: None,
    }
    .build(
        s.dataset_rating_state(),
        move |s: &mut State| s.dataset_rating_access(scope),
        move |s: &mut State, id, _| {
            change(
                s,
                scope,
                BrowserChange::Rating(match id {
                    "positive" => RatingFilter::PositiveOnly,
                    "nonnegative" => RatingFilter::NoNegative,
                    _ => RatingFilter::All,
                }),
            )
        },
        &sk::form_kit(),
        &mut menus,
    );
    let outcome = row().gap(5.0).children(
        [
            (OutcomeFilter::All, "all", "Все", "All"),
            (OutcomeFilter::Accepted, "accepted", "Принятые", "Accepted"),
            (
                OutcomeFilter::NotAccepted,
                "rejected",
                "Не принятые",
                "Not accepted",
            ),
        ]
        .into_iter()
        .map(|(r, key, ru, en)| {
            sk::button_enabled(
                &format!("dataset-outcome-{key}"),
                local(s, ru, en),
                None,
                b.outcome == r,
                edit,
                |visual| visual.grow(1.0).min_w(0.0),
            )
            .on_press(move |s: &mut State| change(s, scope, BrowserChange::Outcome(r)))
            .build()
        }),
    );
    let filters = col()
        .w_full()
        .gap(8.0)
        .child(group(
            local(s, "Диапазон дат (UTC)", "Date range (UTC)"),
            dates,
        ))
        .child(group(
            local(
                s,
                "Персонажи (ничего не отмечено = все)",
                "Characters (none checked = all)",
            ),
            char_list,
        ))
        .child(group(
            local(s, "Фильтр по рейтингу", "Rating filter"),
            rating,
        ))
        .child(group(
            local(s, "Результат запроса", "Request outcome"),
            outcome,
        ))
        .child(sk::field_row(
            local(s, "Модель (точное имя)", "Model (exact name)"),
            sk::line_edit_opt(
                &b.model,
                "dataset-filter-model",
                "Model",
                "".into(),
                edit,
                move |s: &mut State| s.dataset_browser_edit(scope, BrowserField::Model),
            ),
        ))
        .children(
            parsed
                .as_ref()
                .err()
                .map(|e| label(e, 11.0, 400.0, DANGER).wrap()),
        )
        .child(
            row()
                .gap(6.0)
                .child(
                    sk::button_enabled(
                        "dataset-filter-apply",
                        local(s, "Применить фильтры", "Apply filters"),
                        None,
                        true,
                        edit && parsed.is_ok(),
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State| {
                        if s.dataset_browser_admits(scope) {
                            s.apply_dataset_filters()
                        }
                    })
                    .build(),
                )
                .child(
                    sk::button_enabled(
                        "dataset-filter-reset",
                        local(s, "Сбросить", "Reset"),
                        None,
                        false,
                        edit,
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State| s.reset_dataset_browser(scope))
                    .build(),
                ),
        );
    let count = v.samples.matched;
    let offset = v.query.offset;
    let end = offset + v.samples.rows.len();
    let query = v.query.clone();
    let prev = query.clone();
    let next = query.clone();
    let mut records = col().w_full().gap(4.0);

    for sample in &v.samples.rows {
        let id = sample.id;
        let can_delete = usable && !v.enabled && v.delivery.pending == 0;
        let model = sample.model.as_deref().unwrap_or("—");
        let positive = local(s, "Положительная оценка", "Positive rating");
        let negative = local(s, "Отрицательная оценка", "Negative rating");
        records = records.child(
            row()
                .key(format!("dataset-record-{id}"))
                .w_full()
                .items_center()
                .gap(4.0)
                .padding(5.0)
                .radius(5.0)
                .fill(c(SETTINGS_FIELD))
                .child({
                    rune_kit::headless::Button::new(
                        col()
                            .key(format!("dataset-inspect-{id}"))
                            .grow(1.0)
                            .min_w(0.0)
                            .gap(2.0)
                            .child(
                                label(
                                    format!("{} · {model}", sample.character_id),
                                    11.0,
                                    600.0,
                                    TEXT,
                                )
                                .truncate(),
                            )
                            .child(
                                label(sample.timestamp.to_rfc3339(), 10.0, 400.0, MUTED).truncate(),
                            ),
                    )
                    .label(local(s, "Посмотреть запись", "View record"))
                    .disabled(!usable)
                    .on_press(move |s: &mut State| {
                        if s.dataset_browser_admits(scope) {
                            s.inspect_dataset_sample(id);
                        }
                    })
                    .build()
                })
                .children(
                    [
                        (Rating::Positive, '\u{f164}'),
                        (Rating::Negative, '\u{f165}'),
                    ]
                    .into_iter()
                    .map(move |(rating, icon)| {
                        sk::button_enabled(
                            &format!("dataset-rate-{id}-{}", rating.as_i8()),
                            String::new(),
                            Some(icon),
                            sample.rating == Some(rating),
                            usable,
                            |visual| {
                                visual
                                    .w(30.0)
                                    .label(if rating == Rating::Positive {
                                        positive.clone()
                                    } else {
                                        negative.clone()
                                    })
                                    .checked(sample.rating == Some(rating))
                            },
                        )
                        .on_press(move |s: &mut State| s.rate_dataset_sample(scope, id, rating))
                        .build()
                    }),
                )
                .child(
                    sk::button_enabled(
                        &format!("dataset-delete-{id}"),
                        String::new(),
                        Some('\u{f2ed}'),
                        false,
                        can_delete,
                        |visual| {
                            visual
                                .w(30.0)
                                .label(local(s, "Удалить запись", "Delete record"))
                        },
                    )
                    .on_press(move |s: &mut State| s.review_dataset_delete(scope, id))
                    .build(),
                ),
        );
    }
    let mut right = col()
        .w_full()
        .gap(6.0)
        .child(
            label(
                format!(
                    "{}: {count}",
                    local(s, "Записей подходит", "Records matched")
                ),
                13.0,
                650.0,
                TEXT,
            )
            .key("dataset-match-count"),
        )
        .children((!applied).then(|| {
            note(
                s,
                "Примените изменённые фильтры.",
                "Apply the modified filters.",
            )
            .key("dataset-unapplied-filters")
        }))
        .child(
            col()
                .key("dataset-records")
                .h(218.0)
                .w_full()
                .gap(4.0)
                .scroll(ScrollSpec::default())
                .child(records),
        )
        .child(
            row()
                .key("dataset-pagination")
                .w_full()
                .items_center()
                .gap(6.0)
                .child(
                    sk::button_enabled(
                        "dataset-page-prev",
                        "‹".into(),
                        None,
                        false,
                        usable && offset > 0,
                        |visual| visual.label(local(s, "Предыдущая страница", "Previous page")),
                    )
                    .on_press(move |s: &mut State| {
                        s.dataset_page(
                            scope,
                            Query {
                                offset: prev.offset.saturating_sub(PAGE_SIZE),
                                ..prev.clone()
                            },
                        )
                    })
                    .build(),
                )
                .child(sk::hint(format!(
                    "{}–{end} / {count}",
                    if end == 0 { 0 } else { offset + 1 }
                )))
                .child(
                    sk::button_enabled(
                        "dataset-page-next",
                        "›".into(),
                        None,
                        false,
                        usable && end < count,
                        |visual| visual.label(local(s, "Следующая страница", "Next page")),
                    )
                    .on_press(move |s: &mut State| {
                        s.dataset_page(
                            scope,
                            Query {
                                offset: next.offset + PAGE_SIZE,
                                ..next.clone()
                            },
                        )
                    })
                    .build(),
                ),
        );
    if v.enabled || v.delivery.pending > 0 {
        right = right.child(
            note(
                s,
                "Чтобы удалить данные, сначала выключите сбор и перезапустите приложение.",
                "Before deleting data, turn off collection and restart the app.",
            )
            .key("dataset-delete-blocked"),
        );
    }
    if v.samples.unreadable_lines + v.samples.unreadable_outcomes > 0 {
        right = right.child(
            sk::hint(format!(
                "{}: {} / {}",
                local(
                    s,
                    "Нечитаемые записи / результаты",
                    "Unreadable records / outcomes"
                ),
                v.samples.unreadable_lines,
                v.samples.unreadable_outcomes
            ))
            .key("dataset-unreadable"),
        );
    }
    if let Some(id) = b.preview {
        let mut content = col().w_full().gap(6.0).child(
            sk::button_enabled(
                "dataset-preview-back",
                local(s, "К списку записей", "Back to records"),
                None,
                false,
                ready,
                std::convert::identity,
            )
            .on_press(move |s: &mut State| change(s, scope, BrowserChange::DismissDetails))
            .build(),
        );
        if let Some(preview) = v.preview.as_ref().filter(|p| p.id == id) {
            let text = preview.text.clone();
            content = content
                .child(note(
                    s,
                    "Текстовый просмотр; точные метаданные и вложения доступны в JSONL.",
                    "Text preview; exact metadata and attachments are available in JSONL.",
                ))
                .children(preview.truncated.then(|| {
                    note(
                        s,
                        "Показаны первые 64 КиБ текста.",
                        "Showing the first 64 KiB of text.",
                    )
                }))
                .children((preview.omitted_parts > 0).then(|| {
                    sk::hint(format!(
                        "{}: {}",
                        local(s, "Нетекстовых частей пропущено", "Non-text parts omitted"),
                        preview.omitted_parts
                    ))
                }))
                .child(
                    col()
                        .key("dataset-preview-text")
                        .w_full()
                        .h(308.0)
                        .padding(8.0)
                        .scroll(ScrollSpec::default())
                        .fill(c(SETTINGS_FIELD))
                        .radius(6.0)
                        .child(
                            label(&preview.text, 11.0, 400.0, TEXT)
                                .wrap_anywhere()
                                .selectable(true),
                        ),
                )
                .child(
                    sk::button(
                        "dataset-preview-copy",
                        local(s, "Копировать текст", "Copy text"),
                        None,
                        false,
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                        if s.dataset_browser_admits(scope) {
                            tx.copy(text.clone())
                        } else {
                            tx.live_only()
                        }
                    })
                    .build(),
                );
        } else {
            content = content.child(note(s, "Чтение записи…", "Reading record…"));
        }
        right = group(local(s, "Просмотр записи", "Record preview"), content);
    } else if let Some(id) = b.delete {
        let selected = v.samples.rows.iter().find(|r| r.id == id);
        let confirmed = selected.is_some() && !v.enabled && v.delivery.pending == 0;
        right = right.child(
            group(
                local(s, "Удалить выбранную запись?", "Delete selected record?"),
                col()
                    .gap(6.0)
                    .children(selected.map(|r| {
                        sk::hint(format!(
                            "{} · {} · {}",
                            r.character_id,
                            r.model.as_deref().unwrap_or("—"),
                            r.timestamp.to_rfc3339()
                        ))
                    }))
                    .child(label(id.to_string(), 11.0, 400.0, DANGER).wrap_anywhere())
                    .child(note(
                        s,
                        "Это действие необратимо.",
                        "This action is irreversible.",
                    ))
                    .child(
                        row()
                            .gap(6.0)
                            .child(
                                sk::button_enabled(
                                    "dataset-delete-cancel",
                                    local(s, "Отмена", "Cancel"),
                                    None,
                                    false,
                                    ready,
                                    std::convert::identity,
                                )
                                .on_press(move |s: &mut State| {
                                    change(s, scope, BrowserChange::DismissDetails)
                                })
                                .build(),
                            )
                            .child(
                                sk::button_enabled(
                                    "dataset-delete-confirm",
                                    local(s, "Удалить", "Delete"),
                                    None,
                                    true,
                                    ready && confirmed,
                                    std::convert::identity,
                                )
                                .on_press(move |s: &mut State| s.confirm_dataset_delete(scope, id))
                                .build(),
                            ),
                    ),
            )
            .key("dataset-delete-panel"),
        );
    } else {
        right = right.child(
            group(
                local(s, "Формат экспорта", "Export format"),
                export_formats(s, scope, b.format, edit),
            )
            .key("dataset-export-format-panel"),
        );
    }
    let footer = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(
            sk::hint(local(
                s,
                "Экспорт всех совпадений, не только текущей страницы.",
                "Exports every matching record, not just this page.",
            ))
            .grow(1.0),
        )
        .child(
            sk::button(
                "dataset-browser-close",
                local(s, "Закрыть", "Close"),
                None,
                false,
                std::convert::identity,
            )
            .on_press(move |s: &mut State| s.close_dataset_browser(session))
            .build(),
        )
        .child(
            sk::button_enabled(
                "dataset-export",
                local(s, "Экспортировать…", "Export…"),
                None,
                true,
                usable && count > 0 && !s.dataset().export_dialog_pending(),
                std::convert::identity,
            )
            .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                let Some(ticket) = s.begin_dataset_export_dialog(scope) else {
                    tx.live_only();
                    return;
                };
                tx.save_file(
                    FileDialogOptions {
                        title: local(s, "Экспорт набора данных", "Export dataset"),
                        file_name: Some("finetune.jsonl".into()),
                        ..Default::default()
                    }
                    .filter("JSONL", &["jsonl"]),
                    move |s: &mut State, result, _| {
                        s.finish_dataset_export_dialog(ticket, result.map_err(|e| e.to_string()));
                    },
                );
            })
            .build(),
        );
    let mut body = col().w_full().gap(8.0).padding(12.0).child(
        row()
            .w_full()
            .gap(12.0)
            .child(filters.grow(1.0).min_w(0.0))
            .child(right.grow(1.0).min_w(0.0)),
    );
    if let Some(r) = s.dataset().export() {
        body = body.child(sk::hint(match r {
            Ok(r) => format!(
                "{}: {} · {} · {}: {}",
                local(s, "Экспортировано", "Exported"),
                r.written,
                r.output.display(),
                local(s, "Отброшено нетекстовых частей", "Dropped non-text parts"),
                r.dropped_non_text_parts
            ),
            Err(e) => e.clone(),
        }));
    }
    Dialog::new(
        "dataset-browser",
        local(s, "Экспорт данных дообучения", "Export fine-tuning data"),
    )
    .open(true)
    .fit()
    .width(920.0)
    .on_close(move |s: &mut State| s.close_dataset_browser(session))
    .child(
        col()
            .w_full()
            .shrink()
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .child(body),
    )
    .child(footer)
    .build(&sk::form_kit(), layer);
    layer.extend(menus);
}
