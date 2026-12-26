//! Character settings workspace: PyQt library, splitter and detail sections.
use super::super::{characters_state::Choice, settings_kit as sk, state::State, strings, theme::*};
use neuromita::{
    character::{CharacterId, character_definition},
    localization::i18n,
    settings::PresetSelection,
    timeline::domain::MessageRole,
};
use rune::{El, ScrollSpec, TextStyle, col, el, row};
use rune_kit::{
    Dialog, TextInput,
    headless::{Select, SelectOption},
};

fn portrait(s: &State, id: CharacterId, size: f32) -> El {
    s.assets.portrait(id, size).unwrap_or_else(|| {
        el().size(size, size)
            .radius(size / 2.0)
            .fill(c(SETTINGS_HEADING_BG))
            .center()
            .child(sk::glyph('\u{f007}', size * 0.48, MUTED))
    })
}
fn editable(s: &State) -> bool {
    s.character_profile_read().ready()
        && !s.character_profile_read().pending()
        && (s.preview || s.characters_live())
}
fn library(s: &State) -> El {
    let ui = s.character_profile_read();
    let epoch = s.character_surface_epoch();
    let query = s.character_search_read().text.trim().to_lowercase();
    let search = s.t(i18n("settings.characters.search", "Поиск персонажей…"));
    use rune_kit::headless::{RadioGroup, RadioItem};
    let cards = RadioGroup::new("characters-choices")
        .label(s.t(i18n("settings.characters.library", "Библиотека персонажей")))
        .container(col().w_full().gap(6.0))
        .disabled(ui.pending())
        .items(CharacterId::ALL.into_iter().filter_map(|id| {
            let name = s.t(character_definition(id).name);
            if !query.is_empty()
                && !name.to_lowercase().contains(&query)
                && !id.as_str().to_lowercase().contains(&query)
            {
                return None;
            }
            let current = ui.selected() == id;
            let active = s.selection.is_some_and(|v| v.character == id);
            Some(
                RadioItem::new(id.as_str(), name.clone())
                    .checked(current)
                    .visual(
                        row()
                            .key(format!("characters-select-{}", id.as_str()))
                            .w_full()
                            .h(48.0)
                            .radius(9.0)
                            .border(
                                1.0,
                                c(if current {
                                    MUTED
                                } else {
                                    SETTINGS_FIELD_BORDER
                                }),
                            )
                            .fill(c(SETTINGS_PANEL))
                            .hover_fill(c(SETTINGS_BUTTON_HOVER))
                            .px(8.0)
                            .gap(8.0)
                            .items_center()
                            .child(portrait(s, id, 32.0))
                            .child(
                                col()
                                    .grow(1.0)
                                    .min_w(0.0)
                                    .gap(2.0)
                                    .child(label(name, 12.0, 700.0, TEXT).truncate())
                                    .child(
                                        label(format!("id: {id}"), 11.0, 400.0, MUTED).truncate(),
                                    ),
                            )
                            .children(active.then(|| {
                                el().size(8.0, 8.0).radius(4.0).fill(c(SUCCESS)).help(
                                    s.t(i18n("settings.characters.active-chat", "Активна в чате")),
                                )
                            })),
                    ),
            )
        }))
        .on_select(move |s: &mut State, _, id| {
            if s.character_workspace_current(epoch)
                && let Some(id) = CharacterId::parse(id)
            {
                s.character_select(id);
            }
        })
        .build();
    col()
        .key("characters-library")
        .w_full()
        .h_full()
        .min_h(0.0)
        .radius(12.0)
        .fill(c(SETTINGS_PANEL))
        .border(1.0, c(SETTINGS_BORDER))
        .padding(10.0)
        .gap(6.0)
        .child(
            row()
                .w_full()
                .items_center()
                .h(20.0)
                .child(
                    label(
                        s.t(i18n("settings.characters.library", "Библиотека персонажей")),
                        14.0,
                        600.0,
                        TEXT,
                    )
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate(),
                )
                .child(sk::hint(CharacterId::ALL.len().to_string())),
        )
        .child(
            TextInput::new(s.character_search_read())
                .label(search.clone())
                .placeholder(search)
                .width(None)
                .height(38.0)
                .text_style(TextStyle::new(12.0, 400.0))
                .leading_icon(&rune_kit::glyphs::SEARCH)
                .on_edit_opt(move |s: &mut State| s.character_search_at(epoch))
                .build(&sk::form_kit())
                .key("characters-search"),
        )
        .child(
            col()
                .key("characters-list")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .radius(10.0)
                .fill(c(SETTINGS_FIELD))
                .border(1.0, c(SETTINGS_FIELD_BORDER))
                .padding(6.0)
                .scroll(ScrollSpec::default())
                .child(cards),
        )
}
fn info(title: String, value: &str) -> El {
    row()
        .w_full()
        .items_start()
        .gap(8.0)
        .child(label(title, 12.0, 600.0, TEXT))
        .child(
            sk::ink(if value.is_empty() { "—" } else { value })
                .grow(1.0)
                .min_w(0.0)
                .wrap(),
        )
}
struct CharacterSelect<'a> {
    choice: Choice,
    key: &'a str,
    title: String,
    value: String,
    current: Option<&'a str>,
    options: Vec<SelectOption>,
    enabled: bool,
}

fn character_select(s: &State, field: CharacterSelect<'_>) -> Select {
    let CharacterSelect {
        choice,
        key,
        title,
        value,
        current,
        options,
        enabled,
    } = field;
    let epoch = s.character_surface_epoch();
    sk::form_select(
        key,
        sk::field_trigger(s, key, value.clone(), None).h(40.0),
        title,
        current,
        options,
        enabled,
        240.0,
    )
    .current_label(Some(value))
    .open(s.character_profile_read().menu() == Some(choice))
    .on_toggle(move |s: &mut State| s.character_menu_toggle(epoch, choice))
    .on_close(move |s: &mut State| s.character_menu_close(epoch, choice))
}
fn prompt(s: &State, layer: &mut Vec<El>) -> El {
    let ui = s.character_profile_read();
    let info_set = ui.effective_prompt();
    let available = ui.available_sets().count() > 0;
    let title = s.t(i18n("settings.characters.prompt-set", "Набор промптов"));
    let value = info_set
        .map(|p| p.name.clone())
        .or_else(|| ui.draft().prompt_set.clone())
        .unwrap_or_else(|| {
            s.t(i18n(
                "settings.characters.prompt-empty",
                "Наборы промптов не найдены",
            ))
        });
    let epoch = s.character_surface_epoch();
    let options = ui
        .available_sets()
        .map(|p| SelectOption::new(&p.name, &p.name));
    let current = info_set
        .map(|p| p.name.as_str())
        .or(ui.draft().prompt_set.as_deref());
    let select = character_select(
        s,
        CharacterSelect {
            choice: Choice::Prompt,
            key: "characters-prompt",
            title: title.clone(),
            value,
            current,
            options: options.collect(),
            enabled: editable(s) && available,
        },
    )
    .on_choose(move |s: &mut State, id, _| {
        s.character_choose_prompt(epoch, id.to_owned());
    });
    let mut body = col().w_full().gap(8.0).child(select.build(layer));
    if let Some(p) = info_set {
        body = body
            .child(
                info(s.t(i18n("settings.characters.author", "Автор:")), &p.author)
                    .key("characters-prompt-author"),
            )
            .child(
                info(
                    s.t(i18n("settings.characters.version", "Версия:")),
                    &p.version,
                )
                .key("characters-prompt-version"),
            )
            .child(
                label(
                    s.t(i18n("settings.characters.prompt-description", "Описание:")),
                    12.0,
                    600.0,
                    TEXT,
                )
                .key("characters-prompt-description-label"),
            )
            .child(
                sk::ink(if p.description.is_empty() {
                    "—"
                } else {
                    &p.description
                })
                .wrap()
                .key("characters-prompt-description"),
            );
    } else if ui.draft().prompt_set.is_some() {
        body = body.child(
            label(
                s.t(strings::characters_prompt_missing()),
                12.0,
                400.0,
                DANGER,
            )
            .wrap()
            .key("characters-prompt-missing"),
        );
    }
    body = body.child(
        row()
            .key("characters-prompt-actions")
            .w_full()
            .gap(6.0)
            .child(
                sk::button_enabled(
                    "characters-open-prompt",
                    s.t(i18n(
                        "settings.characters.open-prompt-folder",
                        "Открыть папку набора",
                    )),
                    Some('\u{f07c}'),
                    false,
                    s.characters_live() && info_set.is_some() && !ui.dirty() && !ui.pending(),
                    |visual| visual.grow(1.0).min_w(0.0).h(34.0),
                )
                .on_press(move |s: &mut State| {
                    s.character_prompt_folder_at(epoch);
                })
                .build(),
            )
            .child(
                sk::button_enabled(
                    "characters-reload",
                    s.t(i18n("settings.characters.reload", "Перезагрузить")),
                    Some('\u{f021}'),
                    false,
                    s.characters_live(),
                    |visual| visual.grow(1.0).min_w(0.0).h(34.0),
                )
                .on_press(move |s: &mut State| s.character_prompt_refresh_at(epoch))
                .build(),
            ),
    );
    sk::collapsible(s, "characters-prompt", title, None, '\u{f15c}', true, body)
}
fn preset_text(s: &State, value: PresetSelection) -> String {
    match value {
        PresetSelection::Active => {
            let active = s.character_active_preset();
            let name = s
                .character_preset_choices()
                .find(|(id, _, _)| Some(*id) == active)
                .map(|(_, name, _)| name);
            let title = s.t(i18n("settings.preset.active", "Активный пресет"));
            if let Some(name) = name {
                format!("{title} · {name}")
            } else {
                title
            }
        }
        PresetSelection::Specific(id) => s
            .character_preset_choices()
            .find(|(candidate, _, _)| *candidate == id)
            .map(|(_, name, _)| name.to_owned())
            .unwrap_or_else(|| {
                format!(
                    "#{} · {}",
                    id.0,
                    s.t(i18n(
                        "settings.preset.provider-missing",
                        "Провайдер не выбран"
                    ))
                )
            }),
    }
}
fn preset(s: &State, choice: Choice, title: String, layer: &mut Vec<El>) -> El {
    let ui = s.character_profile_read();
    let selected = ui.selection(choice);
    let key = match choice {
        Choice::Common => "characters-common",
        Choice::Reply => "characters-reply",
        Choice::React => "characters-react",
        Choice::Initiate => "characters-initiate",
        _ => unreachable!(),
    };
    let epoch = s.character_surface_epoch();
    let current = match selected {
        PresetSelection::Active => "active".to_owned(),
        PresetSelection::Specific(id) => id.0.to_string(),
    };
    let mut options = vec![SelectOption::new(
        "active",
        s.t(i18n("settings.preset.active", "Активный пресет")),
    )];
    for (id, name, configured) in s.character_preset_choices() {
        let name = if configured {
            name.to_owned()
        } else {
            format!(
                "{} · {}",
                name,
                s.t(i18n(
                    "settings.preset.provider-missing",
                    "Провайдер не выбран"
                ))
            )
        };
        options.push(SelectOption::new(id.0.to_string(), name).disabled(!configured));
    }
    let select = character_select(
        s,
        CharacterSelect {
            choice,
            key,
            title: title.clone(),
            value: preset_text(s, selected),
            current: Some(&current),
            options,
            enabled: editable(s),
        },
    )
    .on_choose(move |s: &mut State, id, _| {
        let value = if id == "active" {
            PresetSelection::Active
        } else {
            let Ok(id) = id.parse::<u32>() else {
                return;
            };
            PresetSelection::Specific(neuromita::generation::PresetId(id))
        };
        s.character_choose_preset(epoch, choice, value);
    });
    col()
        .w_full()
        .gap(6.0)
        .child(sk::ink(title).wrap())
        .child(select.build(layer))
}

fn provider(s: &State, layer: &mut Vec<El>) -> El {
    let epoch = s.character_surface_epoch();
    let on = s.character_profile_read().split();
    let enabled = editable(s);
    let title = s.t(i18n(
        "settings.characters.split-presets",
        "Отдельные пресеты для разных видов генерации",
    ));
    let mut body = col()
        .w_full()
        .gap(10.0)
        .child(sk::hint(s.t(i18n(
            "settings.characters.provider-note",
            "Провайдер задаётся выбранным пресетом генерации.",
        ))))
        .child(
            rune_kit::headless::Checkbox::new(
                on,
                row()
                    .key("characters-split")
                    .items_center()
                    .gap(8.0)
                    .child(
                        el().size(18.0, 18.0)
                            .radius(4.0)
                            .border(1.0, c(SETTINGS_FIELD_BORDER))
                            .fill(c(if on && enabled {
                                ACCENT
                            } else {
                                SETTINGS_FIELD
                            }))
                            .center()
                            .children(on.then(|| {
                                sk::glyph('\u{f00c}', 11.0, if enabled { TEXT } else { MUTED })
                            })),
                    )
                    .child(sk::ink(title.clone()).wrap().grow(1.0).min_w(0.0)),
            )
            .label(title)
            .disabled(!enabled)
            .on_toggle(move |s: &mut State| s.character_toggle_split(epoch))
            .build(),
        );
    if on {
        for (choice, title) in [
            (
                Choice::Reply,
                i18n("settings.operation.reply", "Ответ на сообщение"),
            ),
            (
                Choice::React,
                i18n("settings.operation.react", "Реакция на событие"),
            ),
            (
                Choice::Initiate,
                i18n("settings.operation.initiate", "Инициатива"),
            ),
        ] {
            body = body.child(preset(s, choice, s.t(title), layer));
        }
    } else {
        body = body.child(preset(
            s,
            Choice::Common,
            s.t(i18n(
                "settings.characters.generation-preset",
                "Пресет генерации",
            )),
            layer,
        ));
    }
    sk::collapsible(
        s,
        "characters-provider",
        s.t(i18n(
            "settings.characters.provider",
            "Провайдер для персонажа",
        )),
        None,
        '\u{f1e6}',
        false,
        body,
    )
}
fn debug(s: &State) -> El {
    let mut body = col().w_full().gap(6.0);
    match s.character_debug_read() {
        Some((fields, error)) => {
            if let Some(error) = error {
                body = body.child(label(error, 12.0, 400.0, DANGER).wrap());
            } else if fields.is_empty() {
                body = body.child(sk::hint(s.t(i18n(
                    "settings.characters.debug-empty",
                    "Нет переменных для отображения",
                ))));
            } else {
                for field in fields {
                    body = body.child(info(field.label.clone(), &field.value));
                }
            }
        }
        _ => {
            body = body.child(sk::hint(s.t(i18n(
                "settings.characters.debug-loading",
                "Получение переменных…",
            ))))
        }
    }
    sk::collapsible(
        s,
        "characters-debug",
        s.t(i18n(
            "settings.characters.debug-values",
            "Переменные персонажа",
        )),
        None,
        '\u{f121}',
        false,
        body,
    )
}
fn history(s: &State) -> El {
    let epoch = s.character_data_entry_epoch();
    let title = s.t(strings::characters_history_open());
    sk::collapsible(
        s,
        "characters-history",
        s.t(i18n(
            "settings.characters.history",
            "История персонажа и память",
        )),
        None,
        '\u{f1da}',
        false,
        col()
            .w_full()
            .gap(8.0)
            .child(
                row()
                    .w_full()
                    .items_center()
                    .gap(14.0)
                    .child(
                        col()
                            .grow(1.0)
                            .min_w(0.0)
                            .gap(3.0)
                            .child(sk::ink(title.clone()))
                            .child(sk::hint(s.t(strings::characters_history_note()))),
                    )
                    .child(
                        sk::button_enabled(
                            "characters-history-open",
                            title,
                            Some('\u{f0ce}'),
                            false,
                            s.characters_live(),
                            |visual| visual.w(180.0).h(34.0),
                        )
                        .on_press(move |s: &mut State| {
                            if s.character_data_entry_current(epoch) {
                                s.character_history(0, true);
                            }
                        })
                        .build(),
                    ),
            )
            .child(super::super::character_memory::entry(s))
            .child(super::super::character_inspector::entry(s))
            .child(sk::hint(s.t(strings::characters_history_pending()))),
    )
}
fn history_dialog(s: &State, layer: &mut Vec<El>) {
    let Some(history) = s.character_history_read() else {
        return;
    };
    let scope = s.history_scope().expect("history dialog scope");
    let busy = history.pending().is_some();
    let browse = !busy && history.browse();
    let mut content = col()
        .key("characters-history-body")
        .w_full()
        .gap(10.0)
        .padding(16.0)
        .child(super::super::character_data::tabs(
            s,
            super::super::character_data::Tab::History,
            browse,
        ));
    let feedback = history
        .error()
        .map(|error| (error.to_owned(), DANGER))
        .or_else(|| busy.then(|| (s.t(strings::characters_history_loading()), MUTED)));
    content = content.child(sk::operation_feedback(
        "characters-history-feedback",
        feedback,
    ));
    if let Some(page) = history.page() {
        use crate::desktop::timeline_record::{detail, matches};
        let messages = &page.messages;
        let query = history.filter.text.trim().to_lowercase();
        let detailed = history.detailed;
        let toggle = sk::button_enabled(
            "history-details",
            s.t(i18n("rune.history.fields", "Поля и связи")),
            None,
            detailed,
            browse,
            std::convert::identity,
        )
        .on_press(move |s: &mut State| {
            if let Some(h) = s.history_at(scope) {
                h.toggle_details();
            }
        })
        .build();
        let mut tools = row().w_full().items_center().gap(8.0).child(toggle);
        if detailed {
            let title = s.t(i18n(
                "rune.history.filter",
                "Фильтр этой страницы по ID, полям и тексту",
            ));
            tools = tools.child(
                rune::text_input(&history.filter, TextStyle::new(13.0, 400.0))
                    .key("history-filter")
                    .single_line()
                    .label(title.clone())
                    .placeholder(title, c(MUTED))
                    .grow(1.0)
                    .min_w(0.0)
                    .padding(7.0)
                    .fill(c(SETTINGS_FIELD))
                    .color(c(TEXT))
                    .on_edit_opt(move |s: &mut State| {
                        let h = s.history_at(scope)?;
                        h.detailed.then_some(&mut h.filter)
                    }),
            );
        }
        content = content.child(tools);
        if !s.history_writable() {
            let note = if detailed {
                s.t(i18n("rune.history.preview-info", "Только просмотр. Выберите строку для просмотра полей. Экспорт охватывает всю видимую историю персонажа."))
            } else if s.game_history_read_only() {
                s.t(i18n(
                    "rune.history.game-readonly",
                    "Игровая история доступна только для чтения. Режим задаёт Unity.",
                ))
            } else {
                s.t(i18n(
                    "rune.history.branch-readonly",
                    "Для этой ветки сейчас доступен только просмотр.",
                ))
            };
            content = content.child(sk::hint(note).wrap());
        }
        let start = page.total.saturating_sub(page.offset + messages.len());
        let end = page.total.saturating_sub(page.offset);
        content = content.child(
            sk::hint(format!(
                "{}–{} / {}",
                if messages.is_empty() { 0 } else { start + 1 },
                end,
                page.total
            ))
            .key("characters-history-count"),
        );
        let mut rows = col().key("characters-history-rows").w_full().gap(0.0);
        if messages.is_empty() {
            rows = rows.child(
                sk::hint(s.t(strings::characters_history_empty())).key("characters-history-empty"),
            );
        }
        let mut selected = None;
        let mut count = 0;
        if detailed {
            rows = rows.child(
                row()
                    .w_full()
                    .px(8.0)
                    .gap(10.0)
                    .child(sk::hint("seq").w(55.0))
                    .child(sk::hint(s.t(i18n("rune.history.speaker", "Автор"))).w(112.0))
                    .child(sk::hint("event_id").w(110.0))
                    .child(sk::hint("request_id").w(110.0))
                    .child(sk::hint(s.t(i18n("rune.history.content", "Текст")))),
            );
        }
        for (i, m) in messages.iter().enumerate() {
            if detailed && !matches(m, &query) {
                continue;
            }
            count += 1;
            if history.selected(m.event_id) {
                selected = Some(m);
            }
            let role = match m.role {
                MessageRole::User => s.t(strings::characters_history_user()),
                MessageRole::Assistant => s.t(strings::characters_history_assistant()),
                MessageRole::System => s.t(strings::characters_history_system()),
            };
            let id = m.event_id;
            rows = rows.child(
                rune_kit::headless::Button::new(
                    row()
                        .key(format!("characters-history-message-{}", m.event_id.0))
                        .w_full()
                        .min_h(34.0)
                        .px(8.0)
                        .py(7.0)
                        .gap(10.0)
                        .items_start()
                        .fill(c(if history.selected(id) {
                            ACCENT_SOFT
                        } else if i % 2 == 0 {
                            SETTINGS_FIELD
                        } else {
                            SETTINGS_PANEL
                        }))
                        .child(
                            label(m.sequence.to_string(), 11.0, 400.0, MUTED)
                                .w(55.0)
                                .truncate(),
                        )
                        .child(
                            label(m.speaker.clone().unwrap_or(role), 12.0, 600.0, TEXT)
                                .w(112.0)
                                .wrap(),
                        )
                        .children(
                            detailed.then(|| sk::ink(m.event_id.0.to_string()).w(110.0).truncate()),
                        )
                        .children(detailed.then(|| {
                            sk::ink(m.request_id.map(|id| id.0.to_string()).unwrap_or_default())
                                .w(110.0)
                                .truncate()
                        }))
                        .child(if detailed {
                            sk::ink(&m.content).grow(1.0).min_w(0.0).truncate()
                        } else {
                            sk::ink(&m.content).grow(1.0).min_w(0.0).wrap()
                        }),
                )
                .label(&m.content)
                .disabled(!browse)
                .on_press(move |s: &mut State| {
                    s.character_history_select_at(scope, id);
                })
                .build(),
            );
        }
        content = content.child(
            col()
                .key("characters-history-list")
                .w_full()
                .h(340.0)
                .min_h(0.0)
                .shrink()
                .radius(8.0)
                .border(1.0, c(SETTINGS_BORDER))
                .scroll(ScrollSpec::default())
                .child(rows),
        );
        if detailed {
            content = content.child(sk::hint(format!(
                "{} {count} / {}",
                s.t(i18n("rune.history.on-page", "На странице")),
                messages.len()
            )));
            if let Some(m) = selected {
                content = content.child(detail(s, page.at.branch_id, m).h(240.0));
                if let Some(request) = m.request_id {
                    content = content.child(
                        sk::button(
                            "history-related",
                            s.t(i18n(
                                "rune.history.related",
                                "Показать записи этого запроса на странице",
                            )),
                            None,
                            false,
                            std::convert::identity,
                        )
                        .on_press(move |s: &mut State| {
                            if let Some(h) = s.history_at(scope)
                                && h.detailed
                            {
                                h.filter.replace_text(format!("request_id={}", request.0));
                            }
                        })
                        .build(),
                    );
                }
            }
        }
        let older = page.offset.saturating_add(messages.len());
        let newer = page.offset.saturating_sub(200);
        content = content.child(
            row()
                .key("characters-history-pagination")
                .gap(8.0)
                .child(
                    sk::button_enabled(
                        "characters-history-older",
                        s.t(strings::characters_history_older()),
                        Some('\u{f053}'),
                        false,
                        browse && older < page.total,
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State| {
                        if s.history_scope_current(scope) {
                            s.character_history(older, false);
                        }
                    })
                    .build(),
                )
                .child(
                    sk::button_enabled(
                        "characters-history-newer",
                        s.t(strings::characters_history_newer()),
                        Some('\u{f054}'),
                        false,
                        browse && page.offset > 0,
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State| {
                        if s.history_scope_current(scope) {
                            s.character_history(newer, false);
                        }
                    })
                    .build(),
                )
                .child(spacer()),
        );
        content = content.child(super::super::character_history_actions::view(s));
    }
    let footer = row()
        .key("characters-history-footer")
        .w_full()
        .padding(16.0)
        .gap(8.0)
        .child(
            sk::button_enabled(
                "characters-history-refresh",
                s.t(i18n("settings.characters.reload", "Перезагрузить")),
                Some('\u{f021}'),
                false,
                browse,
                std::convert::identity,
            )
            .on_press(move |s: &mut State| {
                if s.history_scope_current(scope) {
                    s.character_history(0, true);
                }
            })
            .build(),
        )
        .child(spacer())
        .child(
            sk::button_enabled(
                "characters-history-close",
                s.t(i18n("rune.api.close", "Закрыть")),
                None,
                false,
                browse,
                std::convert::identity,
            )
            .on_press(move |s: &mut State| s.history_close_at(scope))
            .build(),
        );
    Dialog::new(
        "characters-history-dialog",
        format!(
            "{} — {}",
            s.t(strings::characters_history_open()),
            s.t(character_definition(s.character_profile_read().selected()).name)
        ),
    )
    .width(940.0)
    .fit()
    .open(true)
    .close_label(s.t(i18n("rune.api.close", "Закрыть")))
    .close_disabled(!browse)
    .on_close(move |s: &mut State| s.history_close_at(scope))
    .child(
        col()
            .key("characters-history-scroll")
            .w_full()
            .shrink()
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .child(content),
    )
    .child(footer)
    .build(&sk::form_kit(), layer);
}
fn editor(s: &State, layer: &mut Vec<El>) -> El {
    let epoch = s.character_surface_epoch();
    let ui = s.character_profile_read();
    let selected = ui.selected();
    let active = s.selection.is_some_and(|v| v.character == selected);
    let header = row()
        .key("characters-header")
        .w_full()
        .min_h(56.0)
        .items_center()
        .gap(14.0)
        .child(portrait(s, selected, 56.0))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(label(s.t(character_definition(selected).name), 20.0, 700.0, TEXT).wrap())
                .child(sk::hint(format!("id: {selected}")))
                .child(sk::hint(if active {
                    s.t(i18n(
                        "settings.characters.chat-identity",
                        "Активный собеседник",
                    ))
                } else {
                    s.t(i18n(
                        "settings.characters.config-only",
                        "Выбрана для настройки",
                    ))
                })),
        );
    let status = if ui.conflict() {
        s.t(strings::characters_conflict())
    } else if let Some(error) = ui.error() {
        error.to_owned()
    } else if ui.pending() {
        s.t(i18n(
            "settings.characters.saving",
            "Сохранение настроек на диск…",
        ))
    } else if ui.dirty() {
        s.t(strings::characters_unsaved())
    } else {
        s.t(i18n("settings.characters.no-changes", "Изменений нет"))
    };
    let buttons = row()
        .w_full()
        .gap(8.0)
        .items_center()
        .child(
            label(
                status,
                11.0,
                400.0,
                if ui.conflict() || ui.error().is_some() {
                    DANGER
                } else {
                    MUTED
                },
            )
            .grow(1.0)
            .min_w(0.0)
            .wrap(),
        )
        .child(
            sk::button_enabled(
                "characters-discard",
                s.t(strings::api_cancel()),
                None,
                false,
                ui.dirty() && !ui.pending(),
                |visual| visual.h(34.0),
            )
            .on_press(move |s: &mut State| {
                if s.character_workspace_current(epoch) {
                    s.character_discard();
                }
            })
            .build(),
        )
        .child(
            sk::button_enabled(
                "characters-save",
                if ui.retry() {
                    s.t(i18n("settings.characters.retry-save", "Повторить"))
                } else {
                    s.t(strings::api_save())
                },
                None,
                true,
                s.characters_live()
                    && (ui.retry()
                        || (!ui.pending() && ui.dirty() && !ui.conflict() && !s.settings_locked())),
                |visual| visual.h(34.0),
            )
            .on_press(move |s: &mut State| {
                if s.character_workspace_current(epoch) {
                    s.character_save();
                }
            })
            .build(),
        );
    let sections = col()
        .w_full()
        .gap(12.0)
        .child(prompt(s, layer))
        .child(provider(s, layer))
        .child(debug(s))
        .child(history(s))
        .child(sk::collapsible(
            s,
            "characters-maintenance",
            s.t(i18n("settings.characters.maintenance", "Обслуживание")),
            None,
            '\u{f013}',
            false,
            super::super::character_memory::maintenance_entry(s),
        ))
        .child(sk::collapsible(
            s,
            "characters-danger",
            s.t(i18n(
                "settings.characters.danger",
                "Опасная зона — все персонажи",
            )),
            None,
            '\u{f071}',
            false,
            super::super::characters_state::global::panel(s, layer),
        ));
    col()
        .key("characters-detail")
        .grow(1.0)
        .min_w(350.0)
        .h_full()
        .min_h(0.0)
        .radius(12.0)
        .fill(c(SETTINGS_PANEL))
        .border(1.0, c(SETTINGS_BORDER))
        .padding(12.0)
        .gap(14.0)
        .child(header)
        .child(buttons)
        .child(
            col()
                .key("characters-detail-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(sections),
        )
}
pub fn view(s: &State, layer: &mut Vec<El>) -> El {
    let epoch = s.character_surface_epoch();
    let page =
        rune_kit::SplitPane::horizontal(s.character_sidebar_ratio(), library(s), editor(s, layer))
            .key("characters-workspace")
            .handle_key("characters-splitter")
            .min_sizes(240.0, 350.0)
            .divider_width(9.0)
            .handle_size(9.0)
            .divider_color(rune::Color::TRANSPARENT)
            .active_color(c(SETTINGS_BUTTON_HOVER))
            .label(s.t(i18n("rune.panels.resize-panels", "Изменить ширину панелей")))
            .tab_stop(true)
            .on_change(move |s: &mut State, ratio| s.character_resize_at(epoch, ratio))
            .build(&sk::form_kit())
            .grow(1.0);
    use super::super::character_data::{Tab, tabs};
    match s.character_data_tab() {
        Some(Tab::History) => history_dialog(s, layer),
        Some(Tab::Memory) => {
            super::super::character_memory::view(s, layer, tabs(s, Tab::Memory, true))
        }
        Some(tab) => super::super::character_inspector::view(s, layer, tabs(s, tab, true)),
        None => {}
    }
    page
}
