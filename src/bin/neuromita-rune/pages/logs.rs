use super::super::{
    components::{button, header},
    log_state,
    resource_state::LogsIntent,
    state::{Page, State},
    theme::*,
};
use neuromita::localization::i18n;
use rune::{El, TextStyle, col, row};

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
    let top = row()
        .w_full()
        .items_center()
        .gap(8.0)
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
    let message = if let Some(error) = u.error {
        label(error, 13.0, 400.0, DANGER).wrap()
    } else if u.empty {
        body(if u.loading {
            s.t(i18n("rune.library.logs.reading", "Чтение журнала…"))
        } else {
            s.t(i18n(
                "rune.library.logs.empty",
                "В журнале пока нет записей.",
            ))
        })
    } else {
        let k = kit();
        rune_kit::LogView::new(State::logs_document)
            .style(TextStyle::new(12.0, 400.0))
            .palette(log_state::palette(&k))
            .plain()
            .wrap(true)
            .wrap_anywhere(true)
            .stick_bottom(true)
            .pad_x(0.0)
            .pad_y(0.0)
            .build(s, &k)
            .key(format!("logs-document-{}", u.document_epoch))
    };
    col()
        .key("page-logs")
        .w_full()
        .h_full()
        .padding(PAGE_PAD)
        .gap(16.0)
        .fill(c(BACKGROUND))
        .child(top)
        .children(background(s, binding))
        .children(
            u.path
                .map(|p| label(p.display().to_string(), 12.0, 400.0, SUBTLE).wrap_anywhere()),
        )
        .children(
            u.folder_error
                .map(|error| label(error, 13.0, 400.0, DANGER).wrap()),
        )
        .child(
            panel()
                .key("logs-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .padding(14.0)
                .child(message),
        )
}
