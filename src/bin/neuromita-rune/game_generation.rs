use super::{components, state::State, strings, theme::*};
use crate::desktop_common::contracts::{Command, GenerationIssue};
use rune::{El, row};

fn message(character: String, issue: GenerationIssue) -> neuromita::localization::LocalizedText {
    use GenerationIssue::*;
    use neuromita::localization::i18n;

    let advice = match issue {
        Restored => return i18n("rune.generation.restored", "{character} — предыдущий ответ не удалось создать. Игра подтвердила запрос. Повторить?")
            .arg("character", character),
        Http(401 | 403) => i18n("rune.generation.access", "Проверьте ключ API и доступ к модели."),
        Http(429) => i18n("rune.generation.quota", "Проверьте квоту и повторите позже."),
        Http(500..=599) => i18n("rune.generation.service", "Сервис недоступен. Повторите позже или смените модель."),
        Http(_) | Configuration => i18n("rune.generation.configuration", "Проверьте адрес API и выбранную модель."),
        Connection => i18n("rune.generation.connection", "Проверьте подключение к API и повторите запрос."),
        Response => i18n("rune.generation.response", "Проверьте формат ответа или смените модель."),
        Retrieval => i18n("rune.generation.retrieval", "Не удалось получить контекст. Проверьте настройки RAG и доступность моделей в AI Hub."),
    };
    let code = match issue {
        Http(code) => format!(" (HTTP {code})"),
        _ => String::new(),
    };
    i18n(
        "rune.generation.failure",
        "{character} — не удалось создать ответ{code}. {advice}",
    )
    .arg("character", character)
    .arg("code", code)
    .arg("advice", advice)
}

pub(super) fn status(s: &State) -> Option<El> {
    let event = s.generation_error?;
    let character = s.t(neuromita::character::character_definition(event.character).name);
    let text = s.t(message(character, event.issue?));
    let binding = s
        .unity_retry
        .filter(|b| b.origin == event.session && b.failed == event.request.0);
    Some(
        row()
            .key("game-generation-status")
            .w_full()
            .items_center()
            .gap(8.0)
            .px(12.0)
            .py(6.0)
            .radius(10.0)
            .border(1.0, c(DANGER))
            .fill(c(PANEL))
            .child(label(text, 14.0, 600.0, DANGER).min_w(0.0).grow(1.0).wrap())
            .children(binding.filter(|_| s.engine_live()).map(|binding| {
                let retry = crate::desktop_common::contracts::GameGeneration {
                    session: binding.recipient,
                    ..event
                };
                components::button(
                    "game-generation-retry",
                    s.t(strings::unity_retry()),
                    std::convert::identity,
                )
                .on_press(move |s: &mut State| {
                    if s.engine_live()
                        && s.generation_error == Some(event)
                        && s.unity_retry == Some(binding)
                        && s.dispatch(Command::RetryUnityReply(retry))
                    {
                        s.generation_error = Some(retry);
                        s.unity_retry = None;
                    }
                })
                .build()
            }))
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
