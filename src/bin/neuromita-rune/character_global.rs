use crate::desktop::{settings_kit as sk, state::State, theme::*};
use crate::desktop_common::contracts::{Command, GlobalIntent, GlobalReceipt};
use neuromita::{localization::i18n, timeline::GlobalAction};
use rune::{El, ScrollSpec, col, row};
use rune_kit::Dialog;
use uuid::Uuid;

#[derive(Default)]
pub(in crate::desktop) struct GlobalUi {
    pending: Option<(Uuid, bool)>,
    receipt: Option<Result<GlobalReceipt, String>>,
    checked: bool,
    version: u64,
}

impl GlobalUi {
    pub(in crate::desktop) fn dismiss(&mut self) {
        if self.pending.is_some_and(|(_, applying)| !applying) {
            self.pending = None;
        }
        self.receipt = None;
        self.checked = false;
        self.version += 1;
    }

    pub(in crate::desktop) fn finish(
        &mut self,
        ticket: Uuid,
        result: Result<GlobalReceipt, String>,
    ) -> bool {
        if self.pending.map(|v| v.0) != Some(ticket) {
            return false;
        }
        self.pending = None;
        self.dismiss();
        self.receipt = Some(result);
        true
    }
}

impl State {
    pub(in crate::desktop) fn global_access(
        &self,
    ) -> Option<(neuromita::timeline::selection::TimelineSelection, bool)> {
        self.chat()
            .conversation()
            .snapshot()
            .map(|view| (view.selection, view.read_only))
    }
}

fn submit(s: &mut State, intent: GlobalIntent) {
    let ticket = Uuid::new_v4();
    let applying = matches!(intent, GlobalIntent::Confirm(_));
    s.characters_ui.global.dismiss();
    if s.dispatch(Command::GlobalMaintenance(ticket, intent)) {
        s.characters_ui.global.pending = Some((ticket, applying));
    }
}

pub(in crate::desktop) fn panel(s: &State, layer: &mut Vec<El>) -> El {
    let ui = &s.characters_ui.global;
    let access = s.global_access();
    let version = ui.version;
    let epoch = s.character_surface_epoch();
    let section = s.settings_section_read("characters-danger", false).binding;
    let current = move |s: &State| {
        s.character_workspace_current(epoch)
            && s.characters_live()
            && access.is_some_and(|(_, read_only)| !read_only)
            && s.global_access() == access
            && s.characters_ui.global.version == version
            && s.characters_ui.global.pending.is_none()
            && section.is_some_and(|b| b.open && s.admits_section(b))
    };
    let enabled = current(s);
    let mut body=col().w_full().gap(10.0).child(label(s.t(i18n("settings.characters.danger-note","Действия затрагивают всех персонажей активной ветки. Журнал событий и другие ветки сохраняются.")),12.0,400.0,DANGER).wrap());
    if s.game_history_read_only() {
        body = body.child(label(s.t(i18n("rune.conversation.game-readonly", "Игровая история доступна только для чтения. Режим задаёт Unity. Выбор персонажа меняет только просмотр.")), 12.0, 500.0, MUTED).wrap());
    }
    for (key, title, action) in [
        (
            "global-reset",
            i18n(
                "settings.characters.global.reset",
                "Сбросить историю и память всех персонажей…",
            ),
            GlobalAction::ResetHistories,
        ),
        (
            "global-purge",
            i18n(
                "settings.characters.global.purge",
                "Очистить удалённые воспоминания…",
            ),
            GlobalAction::PurgeDeleted,
        ),
    ] {
        body = body.child(
            sk::button_enabled(
                key,
                s.t(title),
                Some(char::from_u32(0xf2ed).unwrap()),
                false,
                enabled && ui.receipt.is_none(),
                |v| v.w_full().border(1.0, c(DANGER)),
            )
            .on_press(move |s: &mut State| {
                if current(s) && s.characters_ui.global.receipt.is_none() {
                    submit(s, GlobalIntent::Preview(action));
                }
            })
            .build(),
        );
    }
    if section.is_some_and(|b| b.open) && (ui.pending.is_some() || ui.receipt.is_some()) {
        let applying = ui.pending.is_some_and(|(_, applying)| applying);
        Dialog::new(
            "characters-global-dialog",
            s.t(i18n(
                "settings.characters.danger",
                "Опасная зона — все персонажи",
            )),
        )
        .width(510.0)
        .fit()
        .open(true)
        .close_label(s.t(i18n("rune.api.close", "Закрыть")))
        .close_disabled(applying)
        .on_close(move |s: &mut State| {
            let ui = &mut s.characters_ui.global;
            if ui.version == version && !applying {
                ui.dismiss();
            }
        })
        .child(
            col()
                .key("global-dialog-content")
                .w_full()
                .shrink()
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(dialog_content(s, current)),
        )
        .build(&sk::form_kit(), layer);
    }
    body
}

fn dialog_content(s: &State, current: impl Fn(&State) -> bool + Copy + 'static) -> El {
    let ui = &s.characters_ui.global;
    let enabled = current(s);
    let mut body = col().w_full().px(16.0).pt(4.0).pb(16.0).gap(16.0);
    if ui.pending.is_some() {
        return body.child(sk::hint(
            s.t(i18n("settings.characters.global.busy", "Обработка данных…")),
        ));
    }
    if let Some(Ok(GlobalReceipt::Preview(review))) = &ui.receipt {
        let description = match review.action() {
            GlobalAction::ResetHistories => i18n(
                "settings.characters.global.review-reset",
                "История чата и рабочий контекст будут сброшены. Незащищённые воспоминания будут помечены удалёнными. Файлы диагностики и резервные копии сохранятся.",
            ),
            GlobalAction::PurgeDeleted => i18n(
                "settings.characters.global.review-purge",
                "Помеченные воспоминания будут удалены из текущей памяти. Перед удалением создаётся копия в Backups/Memory. Файлы диагностики и прежние копии сохранятся.",
            ),
        };
        body = body.child(label(s.t(description), 13.0, 400.0, TEXT).wrap());
        let mut counts = vec![
            (
                i18n(
                    "settings.characters.global.affected",
                    "Затронуто персонажей",
                ),
                review.characters(),
            ),
            (
                i18n(
                    "settings.characters.global.memories",
                    "Воспоминаний к удалению",
                ),
                review.memories(),
            ),
            (
                i18n(
                    "settings.characters.global.protected",
                    "Останутся защищёнными",
                ),
                review.protected(),
            ),
        ];
        if review.action() == GlobalAction::ResetHistories {
            counts.insert(
                1,
                (
                    i18n("settings.characters.global.messages", "Сообщений в чате"),
                    review.messages(),
                ),
            );
        }
        let mut summary = sk::card("global-review-counts", 14.0, 10.0).fill(c(SETTINGS_FIELD));
        for (text, count) in counts {
            summary = summary.child(
                row()
                    .w_full()
                    .items_center()
                    .child(label(s.t(text), 13.0, 400.0, MUTED).grow(1.0))
                    .child(label(count.to_string(), 14.0, 700.0, TEXT)),
            );
        }
        body = body.child(summary);
        let mut actions = row().w_full().justify_end().gap(8.0).child(
            sk::button(
                "global-cancel",
                s.t(i18n("settings.characters.global.cancel", "Отмена")),
                None,
                false,
                |v| v.min_w(112.0),
            )
            .on_press(move |s: &mut State| {
                if current(s) {
                    s.characters_ui.global.dismiss();
                }
            })
            .build(),
        );
        if review.can_apply() {
            body = body.child(sk::labeled_checkbox_for(
                "global-consent",
                s.t(i18n(
                    "settings.characters.global.consent",
                    "Подтверждаю действие для всех персонажей",
                )),
                ui.checked,
                enabled,
                move |s: &mut State| {
                    if current(s) {
                        let ui = &mut s.characters_ui.global;
                        ui.checked = !ui.checked;
                        ui.version += 1;
                    }
                },
            ));
            actions = actions.child(
                sk::button_enabled(
                    "global-apply",
                    s.t(i18n("settings.characters.global.apply", "Выполнить")),
                    None,
                    true,
                    enabled && ui.checked,
                    |v| v.min_w(112.0),
                )
                .on_press(move |s: &mut State| {
                    if !current(s) || !s.characters_ui.global.checked {
                        return;
                    }
                    if let Some(Ok(GlobalReceipt::Preview(plan))) =
                        s.characters_ui.global.receipt.take()
                    {
                        submit(s, GlobalIntent::Confirm(plan));
                    }
                })
                .build(),
            );
        } else {
            body = body.child(sk::hint(s.t(i18n(
                "settings.characters.global.empty",
                "Нет помеченных записей для очистки.",
            ))));
        }
        return body.child(actions);
    }
    match &ui.receipt {
        Some(Ok(GlobalReceipt::Applied(path))) => {
            body = body.child(sk::hint(s.t(i18n(
                "settings.characters.global.done",
                "Операция завершена.",
            ))));
            if let Some(path) = path {
                body = body.child(sk::hint(path.display().to_string()));
            }
        }
        Some(Err(message)) => body = body.child(label(message.clone(), 12.0, 400.0, DANGER).wrap()),
        _ => {}
    }
    body
}
