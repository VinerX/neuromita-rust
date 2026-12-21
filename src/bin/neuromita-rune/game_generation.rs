use super::{components, state::State, strings, theme::*};
use crate::desktop_common::contracts::GenerationIssue;
use rune::{El, row};

fn message(issue: GenerationIssue, russian: bool) -> String {
    use GenerationIssue::*;
    let (ru, en) = match issue {
        Http(401 | 403) => (
            "Проверьте ключ API и доступ к модели.",
            "Check the API key and model access.",
        ),
        Http(429) => (
            "Проверьте квоту и повторите позже.",
            "Check your quota and retry later.",
        ),
        Http(500..=599) => (
            "Сервис недоступен. Повторите позже или смените модель.",
            "Service unavailable. Retry later or switch models.",
        ),
        Http(_) | Configuration => (
            "Проверьте адрес API и выбранную модель.",
            "Check the API endpoint and selected model.",
        ),
        Connection => (
            "Проверьте подключение к API и повторите запрос.",
            "Check the API connection and retry.",
        ),
        Response => (
            "Проверьте формат ответа или смените модель.",
            "Check the response format or switch models.",
        ),
    };
    let code = match issue {
        Http(code) => format!(" (HTTP {code})"),
        _ => String::new(),
    };
    if russian {
        format!("Игра — не удалось создать ответ{code}. {ru}")
    } else {
        format!("Game — response generation failed{code}. {en}")
    }
}

pub(super) fn status(s: &State) -> Option<El> {
    let event = s.generation_error?;
    let text = message(event.issue?, s.locale.as_str() == "ru");
    Some(
        row()
            .key("game-generation-status")
            .w_full()
            .items_center()
            .gap(12.0)
            .padding(10.0)
            .fill(c(CONTROL))
            .child(label(text, 14.0, 600.0, DANGER).min_w(0.0).grow(1.0).wrap())
            .child(
                components::button(
                    "game-generation-dismiss",
                    s.t(strings::api_close()),
                    std::convert::identity,
                )
                .on_press(move |s: &mut State| {
                    if s.generation_error == Some(event) {
                        s.generation_error = None;
                    }
                })
                .build(),
            ),
    )
}
