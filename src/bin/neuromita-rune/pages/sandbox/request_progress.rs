//! Request-local presentation; accepted messages still come exclusively from Timeline.
use super::{character_avatar, icon_button};
use crate::desktop::{
    features::chat::{RequestPhase, RequestVisual},
    settings_kit as sk,
    state::{RequestIntent, State},
    strings,
    theme::*,
};
use neuromita::localization::i18n;
use neuromita::{
    character::character_definition,
    presentation::{ConversationSnapshot, GroupPhase},
};
use rune::{El, LoopSpec, Transition, col, el, row};

fn phase_text(s: &State, phase: RequestPhase) -> String {
    match phase {
        RequestPhase::Retrieving(stage) => s.t(strings::retrieval_progress(stage)),
        RequestPhase::Waiting => s.t(i18n("rune.progress.waiting", "Ожидает…")),
        RequestPhase::Thinking => s.t(i18n("rune.progress.thinking", "Думает…")),
        RequestPhase::Typing => s.t(i18n("rune.progress.typing", "Печатает…")),
        RequestPhase::TextReady => s.t(i18n("rune.progress.response-ready", "Ответ готов…")),
        RequestPhase::Voice => s.t(i18n("rune.progress.generating-voice", "Озвучивает…")),
        RequestPhase::Accepting => {
            s.t(i18n("rune.progress.finishing-response", "Завершает ответ…"))
        }
        RequestPhase::VoiceFailed => s.t(i18n(
            "rune.progress.voice-generation-failed",
            "Не удалось озвучить ответ",
        )),
        RequestPhase::TextFailed => s.t(i18n(
            "rune.progress.response-failed",
            "Не удалось получить ответ",
        )),
        RequestPhase::InternalError => {
            s.t(i18n("rune.progress.conversation-error", "Ошибка диалога"))
        }
        RequestPhase::Stopped => s.t(i18n("rune.progress.response-stopped", "Ответ остановлен")),
    }
}

fn game_requests(s: &State) -> impl DoubleEndedIterator<Item = &RequestVisual> {
    let visible = s.sandbox_connected() && !s.sandbox_live();
    s.chat()
        .conversation()
        .game_requests(s.all_mitas_history())
        .filter(move |_| visible)
}

pub(super) fn pending_replies(s: &State) -> impl Iterator<Item = (&RequestVisual, &str)> {
    game_requests(s).filter_map(|request| Some((request, request.game_text()?)))
}

pub(super) fn game_texts(s: &State) -> impl Iterator<Item = El> + '_ {
    let replies: Vec<_> = pending_replies(s).collect();
    let mut counts = std::collections::HashMap::new();
    for (request, _) in &replies {
        let suffix = request.id.0.as_u128() as u32;
        *counts.entry((request.character, None)).or_insert(0) += 1;
        *counts.entry((request.character, Some(suffix))).or_insert(0) += 1;
    }
    replies.into_iter().map(move |(request, text)| {
        let mut name = s.t(character_definition(request.character).name);
        if counts[&(request.character, None)] > 1 {
            let suffix = request.id.0.as_u128() as u32;
            name = if counts[&(request.character, Some(suffix))] == 1 {
                format!("{name} · #{suffix:08x}")
            } else {
                format!("{name} · #{}", request.id.0.simple())
            };
        }
        game_text(s, request, name, text)
    })
}

fn game_text(s: &State, request: &RequestVisual, name: String, text: &str) -> El {
    let body = col()
        .min_w(0.0)
        .gap(5.0)
        .child(
            label(name, 12.0, 700.0, "#FF8FC8")
                .key(format!("game-pending-name-{}", request.id.0))
                .wrap(),
        )
        .child(
            label(text, super::messages::font(s), 400.0, TEXT)
                .key(format!("game-pending-text-{}", request.id.0))
                .wrap_anywhere()
                .selectable(true),
        );
    row()
        .key(format!("game-pending-{}", request.id.0))
        .w_full()
        .gap(9.0)
        .items_start()
        .child(character_avatar(s, request.character, 30.0))
        .child(super::messages::bubble_limit(s, body, 0.0))
        .child(spacer())
}

fn stop_button(s: &State, key: &str, enabled: bool) -> rune_kit::headless::Button {
    sk::button_enabled(
        key,
        s.t(strings::chat_cancel()),
        Some('\u{f04d}'),
        false,
        enabled,
        |v| v.h(32.0),
    )
}

pub(super) fn game_status(s: &State) -> Option<El> {
    let request = s.live_game_progress()?;
    let scope = s.chat_surface_stamp();
    let name = s.t(character_definition(request.character).name);
    Some(
        row()
            .key("game-request-progress")
            .w_full()
            .items_center()
            .gap(8.0)
            .child(label(name, 12.0, 700.0, "#FF8FC8").truncate())
            .child(
                label(phase_text(s, request.phase), 12.0, 550.0, MUTED).key("game-request-phase"),
            )
            .child(dots())
            .children(request.game_stop().map(|(id, source)| {
                let intent = RequestIntent::Cancel(id, source);
                stop_button(s, "game-request-stop", true)
                    .on_press(move |s: &mut State| s.request_intent(scope, intent))
                    .build()
            })),
    )
}

fn dots() -> El {
    row().gap(4.0).items_center().children((0..3).map(|i| {
        el().key(format!("thinking-dot-{i}"))
            .size(5.0, 5.0)
            .radius(2.5)
            .fill(c(ACCENT_HOVER))
            .looping(LoopSpec::opacity(1.0, i as f64 * 0.13, 0.25, 1.0))
    }))
}

pub(super) fn view(s: &State, snapshot: &ConversationSnapshot) -> Option<El> {
    let request = match s.chat().conversation().request_visual() {
        Some(request) => request,
        None => {
            let turn = snapshot.group.as_ref()?.turn.as_ref()?;
            let (status, error, busy) = match &turn.phase {
                GroupPhase::Waiting | GroupPhase::Running => {
                    (s.t(i18n("rune.progress.waiting", "Ожидает…")), None, true)
                }
                GroupPhase::Failed(error) => (
                    s.t(i18n(
                        "rune.progress.group-dialogue-failed",
                        "Не удалось продолжить диалог",
                    )),
                    Some(error.as_str()),
                    false,
                ),
                GroupPhase::Cancelled => (
                    s.t(i18n("rune.progress.dialogue-stopped", "Диалог остановлен")),
                    None,
                    false,
                ),
                GroupPhase::Completed => return None,
            };
            let retry = turn.retryable && !busy;
            return Some(
                row()
                    .key("sandbox-group-progress")
                    .w_full()
                    .gap(9.0)
                    .items_start()
                    .py(5.0)
                    .child(character_avatar(s, turn.speaker, 30.0))
                    .child(super::messages::bubble_limit(
                        s,
                        col()
                            .min_w(0.0)
                            .gap(5.0)
                            .child(label(
                                s.t(character_definition(turn.speaker).name),
                                12.0,
                                700.0,
                                "#FF8FC8",
                            ))
                            .child(
                                row()
                                    .items_center()
                                    .gap(7.0)
                                    .child(label(
                                        status,
                                        12.0,
                                        550.0,
                                        if error.is_some() { DANGER } else { MUTED },
                                    ))
                                    .children(busy.then(dots))
                                    .children(retry.then(|| group_retry_button(s))),
                            )
                            .children(error.map(|e| label(e, 11.0, 400.0, MUTED).wrap_anywhere())),
                        0.0,
                    ))
                    .child(spacer()),
            );
        }
    };
    let id = request.id;
    let game_failure = snapshot.group.is_none()
        && matches!(request.source, neuromita::request::RequestSource::Game(_))
        && matches!(
            request.phase,
            RequestPhase::TextFailed | RequestPhase::InternalError
        );
    if game_failure
        && s.generation_error.is_some_and(|event| {
            event.issue.is_some()
                && event.request == id
                && event.character == request.character
                && request.source == neuromita::request::RequestSource::Game(event.session)
        })
    {
        return None;
    }
    let status = phase_text(s, request.phase);
    let (busy, retry, error, partial) = (
        request.busy,
        request.retry,
        request.error.as_deref(),
        request.partial.as_deref(),
    );
    let scope = s.chat_surface_stamp();
    let name = s.t(character_definition(request.character).name);
    let mut body = col()
        .min_w(0.0)
        .gap(5.0)
        .child(label(name, 12.0, 700.0, "#FF8FC8").wrap())
        .child(
            row()
                .key(if error.is_some() {
                    "sandbox-request-error"
                } else if busy {
                    "sandbox-request-status"
                } else {
                    "sandbox-request-stopped"
                })
                .items_center()
                .gap(7.0)
                .children(error.as_ref().map(|_| sk::glyph('\u{f071}', 12.0, DANGER)))
                .child(
                    label(
                        status,
                        12.0,
                        550.0,
                        if error.is_some() { DANGER } else { MUTED },
                    )
                    .wrap(),
                )
                .children(busy.then(dots))
                .children(
                    snapshot
                        .group
                        .as_ref()
                        .and_then(|g| g.turn.as_ref())
                        .is_some_and(|t| t.retryable && !t.busy())
                        .then(|| group_retry_button(s)),
                )
                .children(retry.then(|| {
                    icon_button(
                        "chat-retry",
                        s.t(i18n("rune.progress.retry-response", "Повторить ответ")),
                        '\u{f021}',
                        28.0,
                        s.sandbox_live(),
                        false,
                    )
                    .on_press(move |s: &mut State| {
                        s.request_intent(scope, RequestIntent::Retry(id))
                    })
                    .build()
                })),
        );
    if let Some((name, executing)) = &request.tool {
        body = body.child(
            row()
                .gap(6.0)
                .items_center()
                .child(sk::glyph('\u{f0ad}', 12.0, SUBTLE))
                .child(
                    label(
                        format!(
                            "{} · {}",
                            if *executing {
                                s.t(i18n("rune.progress.tool", "Инструмент"))
                            } else {
                                s.t(i18n(
                                    "rune.progress.preparing-tool",
                                    "Подготовка инструмента",
                                ))
                            },
                            name
                        ),
                        11.0,
                        500.0,
                        SUBTLE,
                    )
                    .wrap(),
                ),
        );
    }
    if partial.is_some() {
        body = body.child(
            col()
                .key("sandbox-streamed-text")
                .w_fit()
                .min_w(0.0)
                .padding(10.0)
                .radius(12.0)
                .fill(c("#2E1834F4"))
                .border(1.0, c("#FF84BF46"))
                .clip_rounded(12.0)
                .instant_changes()
                .retained(s.sandbox_stream_region(), |s: &State, _| {
                    let text = s
                        .chat()
                        .conversation()
                        .streaming_content()
                        .map_or("", |(_, text)| text);
                    label(text, super::messages::font(s), 400.0, TEXT)
                        .key("sandbox-streamed-label")
                        .wrap_anywhere()
                        .reveal(0.20)
                        .selectable(true)
                }),
        );
    }
    if let Some(error) = error.filter(|_| !game_failure) {
        body = body.child(
            label(error, 11.0, 400.0, MUTED)
                .key("sandbox-request-error-detail")
                .wrap_anywhere()
                .selectable(true),
        );
    }
    Some(
        row()
            .key(format!("chat-progress-{}", id.0))
            .w_full()
            .gap(9.0)
            .items_start()
            .py(5.0)
            .streaming(partial.is_some())
            .transition(Transition::offset(0.0, 5.0).combined(Transition::opacity()))
            .child(
                el().key("chat-progress")
                    .size(30.0, 30.0)
                    .child(character_avatar(s, request.character, 30.0)),
            )
            .child(super::messages::bubble_limit(s, body, 0.0))
            .child(spacer()),
    )
}

fn group_retry_button(s: &State) -> El {
    let scope = s.chat_surface_stamp();
    let intent = s.group_attempt().map(RequestIntent::RetryGroup);
    icon_button(
        "chat-group-retry",
        s.t(i18n(
            "rune.progress.resume-group-replies",
            "Продолжить ответы группы",
        )),
        '\u{f021}',
        28.0,
        s.sandbox_live() && intent.is_some(),
        false,
    )
    .on_press(move |s: &mut State| {
        if let Some(intent) = intent {
            s.request_intent(scope, intent);
        }
    })
    .build()
}

pub(super) fn send_button(s: &State) -> El {
    let scope = s.chat_surface_stamp();
    if s.group_busy() {
        let intent = s.group_attempt().map(RequestIntent::CancelGroup);
        return stop_button(s, "chat-send", s.sandbox_live() && intent.is_some())
            .on_press(move |s: &mut State| {
                if let Some(intent) = intent {
                    s.request_intent(scope, intent);
                }
            })
            .build();
    }
    if let Some(request) = s.chat().conversation().active_request() {
        let id = request.metadata.id;
        let source = request.metadata.source;
        let can_cancel = s.sandbox_live()
            && request.snapshot.can_cancel()
            && request.snapshot.cancel_reason.is_none();
        return stop_button(s, "chat-send", can_cancel)
            .on_press(move |s: &mut State| {
                s.request_intent(scope, RequestIntent::Cancel(id, source))
            })
            .build();
    }
    let binding = s.submit_binding();
    let ready = binding.is_some();
    icon_button(
        "chat-send",
        s.t(strings::chat_send()),
        '\u{f1d8}',
        36.0,
        ready,
        false,
    )
    .on_press(move |s: &mut State| s.submit_at(binding))
    .build()
    .radius(9.0)
    .fill(c(if ready { ACCENT } else { CONTROL }))
    .hover_fill(c(ACCENT_HOVER))
}
