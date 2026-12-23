use super::*;
use neuromita::presentation::ChatRoster;
use std::sync::Arc;

pub(super) fn switcher(s: &State) -> El {
    let epoch = s.navigation_epoch();
    let hardcore = s.personal.viewing_hardcore();
    let choice = |key: &str, title: String, target: bool| {
        let enabled =
            s.personal.mode_known() && (s.personal.current().is_some() || s.selection.is_some());
        sk::button_enabled(key, title, None, hardcore == target, enabled, |el| {
            el.h(32.0).checked(hardcore == target)
        })
        .on_press(move |s: &mut State| s.choose_history(epoch, target))
        .build()
    };
    row()
        .key("history-source")
        .w_full()
        .max_w(CHAT_WIDTH)
        .items_center()
        .gap(6.0)
        .child(label(
            s.t(i18n("rune.personal.view", "История")),
            13.0,
            600.0,
            MUTED,
        ))
        .child(choice("history-hardcore", "Hardcore".to_owned(), true))
        .child(choice(
            "history-sandbox",
            s.t(strings::nav_sandbox()),
            false,
        ))
        .child(spacer())
        .child(
            label(
                format!(
                    "{} · {}",
                    s.t(i18n("rune.personal.game", "Режим игры")),
                    s.active_chat_mode()
                ),
                13.0,
                650.0,
                TEXT,
            )
            .key("history-live-mode")
            .truncate(),
        )
}

fn picker(s: &State, id: CharacterId, layer: &mut Vec<El>) -> El {
    let epoch = s.navigation_epoch();
    let title = s.t(character_definition(id).name);
    let options = CharacterId::ALL.into_iter().map(|id| {
        rune_kit::headless::SelectOption::new(id.as_str(), s.t(character_definition(id).name))
    });
    let key = "personal-character";
    sk::form_select(
        key,
        sk::field_trigger(s, key, title.clone(), None),
        s.t(strings::hub_character()),
        Some(id.as_str()),
        options,
        true,
        220.0,
    )
    .current_label(Some(title))
    .open(s.personal.picker)
    .on_toggle(move |s: &mut State| {
        if s.personal_current(epoch) {
            s.personal.picker = !s.personal.picker;
        }
    })
    .on_close(move |s: &mut State| {
        if s.personal_current(epoch) {
            s.personal.picker = false;
        }
    })
    .on_choose(move |s: &mut State, value, _| {
        if let Some(id) = CharacterId::parse(value) {
            s.personal_choose(epoch, id)
        }
    })
    .build(layer)
}

fn history(
    s: &State,
    snapshot: Arc<neuromita::presentation::ConversationSnapshot>,
    rows: Arc<crate::desktop::features::chat::HistoryRows>,
    roster: ChatRoster,
) -> El {
    let show = show_system(s);
    use crate::desktop::features::chat::HistoryRowKind;
    let count = rows.len(show);
    if count == 0 {
        return col().w_full().grow(1.0).center().child(sk::hint(
            s.t(i18n("rune.personal.empty", "Здесь пока нет сообщений.")),
        ));
    }
    let keys = rows.clone();
    let version = (snapshot.at.branch_id, snapshot.at.through, show);
    col()
        .key(roster_key("personal-scroll", roster))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: true })
        .scroll_anchor()
        .child(
            col()
                .key("personal-rows")
                .w_full()
                .gap(MESSAGE_GAP)
                .py(10.0)
                .px(6.0)
                .growth(rune::GrowthSpec::default())
                .virtual_rows(
                    count,
                    72.0,
                    move |_: &State, i| keys.row(show, i).key.to_owned().into(),
                    move |s: &State, i| {
                        let row = rows.row(show, i);
                        match row.kind {
                            HistoryRowKind::Message => messages::personal(s, &snapshot, &snapshot.messages[row.message]),
                            HistoryRowKind::Participants => {
                                let set = &snapshot.participants[&row.event];
                                let active = rows.last_marker == Some(row.event) && roster.audience(neuromita::timeline::conversation::ConversationSpeaker::Player).participants == *set;
                                participants::marker(s, row.key.to_owned(), set, active)
                            }
                        }
                    },
                )
                .virtual_rows_version(version),
        )
}

pub(super) fn page(s: &State, layer: &mut Vec<El>) -> El {
    let epoch = s.navigation_epoch();
    let (roster, thread) = s.personal.current().expect("active personal thread");
    let hardcore = s.personal.viewing_hardcore();
    let setup = thread
        .history
        .as_ref()
        .is_some_and(|h| h.preset_setup_required);
    let picker = if hardcore {
        let id = roster.members().next().expect("nonempty roster");
        row()
            .items_center()
            .gap(6.0)
            .child(character_avatar(s, id, 26.0))
            .child(picker(s, id, layer).grow(1.0).min_w(0.0))
    } else {
        inspector::character_choice(s, layer)
    };
    let header = chat_header(
        s,
        "personal-header",
        if hardcore {
            "Hardcore".to_owned()
        } else {
            s.t(strings::nav_sandbox())
        },
        picker,
        thread.history.as_deref(),
        row()
            .gap(6.0)
            .items_center()
            .child(
                icon_button(
                    "personal-request-context",
                    s.t(i18n(
                        "rune.diagnostics.title",
                        "Просмотр контекста запроса и ответа",
                    )),
                    '\u{f121}',
                    32.0,
                    s.personal_connected()
                        && s.origin().is_some()
                        && s.personal_diagnostic_request().is_some(),
                    false,
                )
                .on_press(move |s: &mut State| s.personal_diagnostics(epoch))
                .build(),
            )
            .child(
                icon_button(
                    "personal-model-settings",
                    s.t(strings::settings_tab_models()),
                    '\u{f013}',
                    32.0,
                    s.settings.is_some(),
                    false,
                )
                .on_press(move |s: &mut State| {
                    if s.personal_current(epoch) {
                        s.navigate_settings(crate::desktop::settings_state::Tab::Section(
                            neuromita::settings::SettingsArea::Models,
                        ));
                    }
                })
                .build(),
            )
            .child(
                icon_button(
                    "personal-refresh",
                    s.t(strings::refresh()),
                    '\u{f021}',
                    32.0,
                    s.personal_connected() && !thread.busy(),
                    false,
                )
                .on_press(move |s: &mut State| s.personal_reload(epoch))
                .build(),
            ),
    );
    col()
        .key("personal-chat")
        .w_full()
        .max_w(CHAT_WIDTH)
        .grow(1.0)
        .min_h(0.0)
        .gap(8.0)
        .child(header)
        .child(sk::hint(if hardcore {
            s.t(i18n(
                "rune.history.saved",
                "Сохранённая история Hardcore. Только чтение.",
            ))
        } else {
            s.t(i18n(
                "rune.personal.note",
                "Сообщения сохраняются в песочнице и не влияют на Hardcore.",
            ))
        }))
        .child(thread.history.as_ref().map_or_else(spacer, |h| {
            history(s, h.clone(), thread.rows.clone(), roster)
        }))
        .children(thread.failure.as_deref().map(|error| {
            match error {
                "no_hardcore_history" => sk::hint(s.t(i18n(
                    "rune.history.no-hardcore",
                    "Сохранённых прохождений Hardcore пока нет.",
                )))
                .key("history-no-hardcore"),
                _ => label(error, 12.0, 500.0, DANGER).truncate().help(error),
            }
        }))
        .children((!hardcore && thread.interrupted).then(|| {
            sk::hint(s.t(i18n(
                "rune.personal.interrupted",
                "Связь прервалась. Перед повторной отправкой проверьте историю.",
            )))
        }))
        .children(
            (thread.history.is_none() && !thread.busy() && thread.failure.is_none())
                .then(|| sk::hint(s.t(strings::core_unavailable()))),
        )
        .children((!hardcore && setup).then(|| {
            sk::hint(s.t(i18n(
                "rune.personal.setup",
                "Для отправки выберите пресет в настройках API.",
            )))
        }))
        .children(
            (hardcore && thread.busy())
                .then(|| sk::hint(s.t(i18n("rune.personal.loading", "Загрузка истории…")))),
        )
        .children((!hardcore).then(|| {
            composer(
                s,
                roster,
                &thread.editor,
                setup,
                thread.busy(),
                thread.sending(),
            )
        }))
}

fn roster_key(prefix: &str, roster: ChatRoster) -> String {
    let members = roster
        .members()
        .map(CharacterId::as_str)
        .collect::<Vec<_>>()
        .join("-");
    format!("{prefix}-{members}")
}

fn composer(
    s: &State,
    roster: ChatRoster,
    editor: &rune::TextEdit,
    setup: bool,
    busy: bool,
    sending: bool,
) -> El {
    let epoch = s.navigation_epoch();
    let editable = s.personal_editable(epoch);
    let can_send = editable && !setup && !editor.text.trim().is_empty();
    let title = s.t(i18n("rune.personal.message", "Сообщение в песочнице"));
    let input = text_input(editor, TextStyle::new(14.0, 450.0))
        .key(roster_key("personal-input", roster))
        .label(&title)
        .placeholder(title, c(MUTED))
        .w_full()
        .min_w(0.0)
        .min_h(36.0)
        .padding(5.0)
        .color(c(TEXT))
        .disabled(!editable)
        .on_edit_opt(rune::edit_access_opt(move |s: &mut State| {
            s.personal_editor(epoch)
        }))
        .on_input_change(|_: &mut State, _| {})
        .on_input_key(move |s: &mut State, ev, tx| {
            if ev.key == rune::Key::Enter
                && !ev.mods.shift
                && !ev.mods.ctrl
                && !ev.mods.cmd
                && !ev.mods.alt
            {
                if !tx.key_repeat() {
                    s.personal_submit(epoch);
                }
                true
            } else {
                false
            }
        });
    col()
        .key("personal-composer")
        .w_full()
        .gap(3.0)
        .padding(8.0)
        .radius(11.0)
        .fill(c(PANEL))
        .border(1.0, c(BORDER))
        .child(rune::auto_grow(input, 1, 4).max_h(80.0).min_h(36.0))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .items_center()
                .children(busy.then(|| {
                    sk::hint(if sending {
                        s.t(i18n("rune.personal.wait", "Ожидание ответа…"))
                    } else {
                        s.t(i18n("rune.personal.loading", "Загрузка истории…"))
                    })
                }))
                .child(spacer())
                .child(label("Shift + Enter", 10.0, 450.0, SUBTLE))
                .child(
                    icon_button(
                        "personal-send",
                        s.t(strings::chat_send()),
                        '\u{f1d8}',
                        34.0,
                        can_send,
                        false,
                    )
                    .on_press(move |s: &mut State| s.personal_submit(epoch))
                    .build(),
                ),
        )
}
