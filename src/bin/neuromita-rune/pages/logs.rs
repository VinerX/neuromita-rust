use super::super::{
    components::{button, header},
    log_state,
    resource_state::LogsIntent,
    state::{Page, State},
    theme::*,
};
use rune::{El, TextStyle, col, row};
fn local(s: &State, ru: &str, en: &str) -> String {
    if s.locale.as_str() == "ru" {
        ru.into()
    } else {
        en.into()
    }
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
                local(
                    s,
                    "Живой журнал текущего сеанса · до 500 строк · каждые 2 с",
                    "Live session log · up to 500 lines · every 2 s",
                ),
            )
            .grow(1.0)
            .min_w(0.0),
        )
        .child(
            button(
                "logs-refresh",
                local(s, "Обновить", "Refresh"),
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
                local(s, "Копировать", "Copy"),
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
                local(s, "Диагностика", "Diagnostics"),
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
                local(s, "Папка логов", "Logs folder"),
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
            local(s, "Чтение журнала…", "Reading log…")
        } else {
            local(s, "В журнале пока нет записей.", "No log entries yet.")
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
