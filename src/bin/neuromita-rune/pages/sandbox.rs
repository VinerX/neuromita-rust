use super::super::strings;
use super::super::{components::error_message, state::State, theme::*};
use crate::desktop::sandbox_state::AttachmentIntent;
use neuromita::character::{CharacterId, character_definition};
use neuromita::localization::i18n;
use rune::{El, ScrollFade, ScrollSpec, SurfaceFit, TextStyle, col, el, row, text_input};
mod inspector;
mod message_media;
mod messages;
mod participants;
mod personal;
mod request_progress;

use super::super::{
    features::chat::{ChangeKind, ChangePhase},
    settings_kit as sk,
};
use crate::desktop::components::speech_surface;

pub(super) use crate::desktop::components::control_visuals::icon_button;

fn action_scope(s: &State) -> impl Fn(&State) -> bool + Copy + use<> {
    let stamp = s.chat_surface_stamp();
    move |s| s.chat_surface_current(stamp)
}

pub(super) fn letter_avatar(name: &str, size: f32, background: &str, ink: &str) -> El {
    let letter = name
        .chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().collect::<String>())
        .unwrap_or_else(|| "?".into());
    el().size(size, size)
        .radius(size / 2.0)
        .fill(c(background))
        .center()
        .child(label(letter, (size * 0.42).max(10.0), 700.0, ink))
}

pub(super) fn character_avatar(s: &State, id: CharacterId, size: f32) -> El {
    s.assets.portrait(id, size).unwrap_or_else(|| {
        letter_avatar(
            &s.t(character_definition(id).name),
            size,
            "#63364F",
            "#FFE0F1",
        )
    })
}

const CHAT_WIDTH: f32 = 900.0;
const MESSAGE_GAP: f32 = 6.0;

fn header_bar(s: &State, layer: &mut Vec<El>) -> El {
    let stamp = s.chat_surface_stamp();
    let picker = inspector::character_choice(s, layer);
    let title = if s.game_history_read_only() {
        format!(
            "{} · {}",
            s.active_chat_mode(),
            s.t(i18n("rune.conversation.view-as", "Просмотр"))
        )
    } else {
        s.active_chat_mode()
    };
    let actions = row().gap(8.0).items_center()
        .child(icon_button("sandbox-request-context", s.t(i18n("rune.conversation.last-context", "Последний ответ в игровой ленте. Для другой реплики нажмите на неё правой кнопкой и выберите «RAG и память».")), '\u{f121}', 36.0, s.sandbox_connected(), false)
            .on_press(move |s: &mut State| if s.chat_surface_current(stamp) { s.sandbox_diagnostics(); }).build())
        .child(inspector::trigger(s));
    chat_header(
        s,
        "sandbox-header",
        title,
        picker,
        s.chat().conversation().snapshot(),
        actions,
    )
}

fn chat_header(
    s: &State,
    key: &'static str,
    title: String,
    picker: El,
    snapshot: Option<&neuromita::presentation::ConversationSnapshot>,
    actions: El,
) -> El {
    let model = inspector::snapshot_model_name(s, snapshot);
    row()
        .key(key)
        .w_full()
        .max_w(CHAT_WIDTH)
        .h(44.0)
        .gap(10.0)
        .items_center()
        .child(
            label(title, 22.0, 750.0, TEXT)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .child(picker.w(176.0))
        .child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .gap(12.0)
                .items_center()
                .justify_end()
                .child(
                    col()
                        .key("sandbox-active-model")
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .items_end()
                        .child(
                            label(&model, 12.0, 550.0, MUTED)
                                .w_full()
                                .truncate()
                                .help(model)
                                .align(rune::Align::End),
                        )
                        .children(token_usage(s, snapshot)),
                )
                .child(actions),
        )
}

fn token_usage(
    s: &State,
    snapshot: Option<&neuromita::presentation::ConversationSnapshot>,
) -> Option<El> {
    let usage = snapshot?.latest_usage.as_ref()?;
    let actual = usage.actual.as_ref();
    let estimate = &usage.estimated;
    let count = |reported: Option<u64>, estimated: u64| {
        reported.map(|n| n.to_string()).unwrap_or_else(|| {
            if estimate.method.is_empty() {
                "—".into()
            } else {
                format!("~{estimated}")
            }
        })
    };
    let input = count(actual.and_then(|v| v.input_tokens), estimate.input_tokens);
    let output = count(actual.and_then(|v| v.output_tokens), estimate.output_tokens);
    let total = count(actual.and_then(|v| v.total_tokens), estimate.total_tokens);
    let cache = actual
        .and_then(|v| v.cached_input_tokens)
        .map(|n| format!(" · {} {n}", s.t(i18n("rune.conversation.cache", "кэш"))))
        .unwrap_or_default();
    let text = format!(
        "{} {input} · {} {output} · {} {total}{cache}",
        s.t(i18n("rune.conversation.context", "Контекст")),
        s.t(i18n("rune.conversation.reply", "ответ")),
        s.t(i18n("rune.conversation.total", "всего"))
    );
    let hint = s.t(i18n(
        "rune.conversation.last-tokens",
        "Токены последней реплики. ~ — расчётная оценка.",
    ));
    Some(
        label(&text, 11.0, 500.0, MUTED)
            .key("sandbox-token-usage")
            .w_full()
            .truncate()
            .align(rune::Align::End)
            .help(format!("{text}\n{hint}")),
    )
}

const ATTACH_TRIGGER: &str = "sandbox-toggle-capture";

fn can_attach(s: &State) -> bool {
    s.can_attach()
}

fn attachment_item(
    id: &str,
    title: String,
    icon: char,
    enabled: bool,
) -> rune_kit::headless::MenuItem {
    let visual = sk::button_visual(id, title.clone(), Some(icon), false, enabled)
        .w_full()
        .h(32.0)
        .justify_start()
        .fill(c(TRANSPARENT))
        .border(1.0, c(TRANSPARENT));
    rune_kit::headless::MenuItem::new(id, title)
        .disabled(!enabled)
        .visual(visual)
}

fn attachments(s: &State, layer: &mut Vec<El>) {
    if !s.attachment_open() || !can_attach(s) {
        return;
    }
    let binding = s.attachment_binding();
    let close = move |s: &mut State| s.attachment_close(binding);
    let available = s.capture_view().is_some_and(|view| view.available);
    let permissions = s.settings.as_ref().map(|snapshot| &snapshot.values.capture);
    let screen_allowed = available && permissions.is_some_and(|v| v.screen_allowed);
    let webcam_allowed = available && permissions.is_some_and(|v| v.webcam_allowed);
    let selected = permissions
        .and_then(|v| v.camera.device_id.as_deref())
        .map(str::to_owned);
    let title = s.t(i18n("rune.chat-panel.choose-file", "Выберите файл"));
    let menu = rune_kit::headless::Menu::new("sandbox-attachment")
        .label(s.t(i18n("rune.chat-panel.attach", "Прикрепить")))
        .container(
            col()
                .w(216.0)
                .padding(5.0)
                .radius(11.0)
                .fill(c(PANEL))
                .border(1.0, c(BORDER))
                .shadow(4.0, 18.0, c("#00000066")),
        )
        .item(attachment_item(
            "file",
            s.t(i18n("rune.chat-panel.file", "Файл")),
            '\u{f15b}',
            true,
        ))
        .item(attachment_item(
            "screen",
            s.t(i18n("rune.chat-panel.screenshot", "Снимок экрана")),
            '\u{f108}',
            screen_allowed,
        ))
        .item(attachment_item(
            "camera",
            if selected.is_some() {
                s.t(i18n("rune.chat-panel.webcam-snapshot", "Кадр с веб-камеры"))
            } else {
                s.t(i18n("rune.chat-panel.choose-webcam", "Выбрать веб-камеру…"))
            },
            '\u{f030}',
            webcam_allowed,
        ))
        .on_choose_tx(move |s: &mut State, _, id, tx| {
            let intent = match id {
                "file" => AttachmentIntent::File(title.clone()),
                "screen" if screen_allowed => AttachmentIntent::Screen,
                "camera" if webcam_allowed => AttachmentIntent::Camera(selected.clone()),
                _ => {
                    tx.live_only();
                    return;
                }
            };
            s.attachment_intent(binding, intent, tx);
        })
        .build()
        .focus_return(ATTACH_TRIGGER)
        .modal(true, close)
        .anchored_fit(ATTACH_TRIGGER, rune::Side::Top, rune::Align::Start, 6.0);
    layer.push(menu);
}

fn preset_setup(s: &State) -> Option<El> {
    if !s.sandbox_requires_preset_setup() {
        return None;
    }
    let stamp = s.chat_surface_stamp();
    Some(
        panel()
            .key("sandbox-preset-setup")
            .w_full()
            .padding(10.0)
            .gap(6.0)
            .child(
                label(
                    s.t(i18n(
                        "rune.chat-panel.configure-a-preset-first",
                        "Настройте сначала пресет",
                    )),
                    14.0,
                    700.0,
                    TEXT,
                )
                .wrap(),
            )
            .child(sk::hint(s.t(i18n(
                "rune.chat-panel.create-and-select-an-api",
                "Без API-пресета отправка недоступна.",
            ))))
            .child(
                row().child(
                    sk::button(
                        "sandbox-open-preset-settings",
                        s.t(i18n(
                            "rune.chat-panel.open-api-settings",
                            "Открыть API-настройки",
                        )),
                        None,
                        false,
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State| s.sandbox_open_preset_setup(stamp))
                    .build(),
                ),
            ),
    )
}

fn composer(s: &State) -> El {
    let read = s.chat_composer_read();
    let stamp = read.stamp;
    let input = text_input(
        read.preview.as_ref().unwrap_or(read.editor),
        TextStyle::new(14.0, 450.0),
    )
    .key("chat-input")
    .label(s.t(i18n("rune.chat-panel.message", "Сообщение")))
    .w_full()
    .min_w(0.0)
    .min_h(36.0)
    .padding(5.0)
    .color(c(TEXT))
    .placeholder(
        s.t(i18n(
            "rune.chat-panel.write-something-to-mita",
            "Напиши что-нибудь Мите…",
        )),
        c(MUTED),
    )
    .disabled(!read.live || read.pending);
    let input = if read.preview.is_some() {
        input.read_only(true).label(s.t(i18n(
            "rune.chat-panel.recognizing-speech",
            "Распознавание речи",
        )))
    } else {
        input
            .on_edit_opt(rune::edit_access_opt(move |s: &mut State| {
                s.chat_editor_at(stamp)
            }))
            .on_input_change(move |s: &mut State, _| {
                if s.chat_editor_current(stamp) {
                    s.draft_changed()
                }
            })
            .on_input_key(move |s: &mut State, ev, tx| {
                if !s.chat_editor_current(stamp) {
                    return false;
                }
                if ev.key == rune::Key::Enter
                    && !ev.mods.shift
                    && !ev.mods.ctrl
                    && !ev.mods.cmd
                    && !ev.mods.alt
                {
                    if !tx.key_repeat() {
                        s.submit_current();
                    }
                    true
                } else {
                    false
                }
            })
    };
    let attachment = s.attachment_binding();
    let controls = row()
        .w_full()
        .min_h(36.0)
        .items_center()
        .gap(4.0)
        .child(
            icon_button(
                ATTACH_TRIGGER,
                s.t(i18n("rune.chat-panel.attach", "Прикрепить")),
                '\u{f0c6}',
                32.0,
                can_attach(s),
                s.attachment_open(),
            )
            .expanded(s.attachment_open())
            .has_popup(rune::HasPopup::Menu)
            .controls("sandbox-attachment-menu")
            .on_press(move |s: &mut State| s.attachment_toggle(attachment))
            .build(),
        )
        .child(speech_surface::microphone(s))
        .children(read.retry.map(|binding| {
            icon_button(
                "sandbox-draft-retry",
                s.t(i18n(
                    "rune.chat-panel.retry-draft-sync",
                    "Повторить синхронизацию черновика",
                )),
                '\u{f021}',
                32.0,
                read.retry_enabled,
                false,
            )
            .on_press(move |s: &mut State| s.chat_retry_draft_at(binding))
            .build()
        }))
        .child(spacer())
        .children(
            (!s.group_busy() && s.chat().conversation().active_request().is_none())
                .then(|| label("Shift + Enter", 10.0, 450.0, SUBTLE).truncate()),
        )
        .child(request_progress::send_button(s));
    let border = if s.sandbox_composer_accent() {
        ACCENT_BORDER
    } else {
        BORDER
    };
    let input_box = col()
        .key("chat-composer")
        .w_full()
        .gap(3.0)
        .padding(8.0)
        .radius(11.0)
        .fill(c(PANEL))
        .border(1.0, c(border))
        .child(rune::auto_grow(input, 1, 4).max_h(80.0).min_h(36.0))
        .child(controls);

    // The staged attachment raises the outer composer outline (6899d134).
    // Only the explicit preview uses this tray; the source menu stays floating.
    let composer = if let Some(media) = media_controls(s, &read) {
        col()
            .key("sandbox-attachment-tray")
            .w_full()
            .gap(0.0)
            .radius(12.0)
            .fill(c(SIDEBAR))
            .border(1.0, c(border))
            .child(col().w_full().px(9.0).pt(7.0).pb(4.0).child(media))
            .child(input_box)
    } else {
        input_box
    };
    col()
        .key("sandbox-composer-stack")
        .w_full()
        .min_w(0.0)
        .gap(6.0)
        .children(preset_setup(s))
        .children(speech_surface::transcript_strip(s, border))
        .child(composer)
}

fn confirmation(s: &State) -> Option<El> {
    let binding = s.chat_change_read()?;
    let flow = binding.flow;
    let title = match flow.kind {
        ChangeKind::Reset => s.t(i18n(
            "rune.conversation.reset-confirm",
            "Сбросить контекст персонажа?",
        )),
        ChangeKind::Hide(_) => s.t(i18n("rune.conversation.hide-confirm", "Скрыть сообщение?")),
        ChangeKind::Revise(_) => s.t(i18n(
            "rune.conversation.save-confirm",
            "Сохранить изменения сообщения?",
        )),
    };
    let detail = match flow.phase {
        ChangePhase::Preview => s.t(i18n(
            "rune.chat-panel.preparing-operation",
            "Подготовка операции…",
        )),
        ChangePhase::Confirm(_) if !s.can_confirm_change(flow) => s.t(i18n(
            "rune.conversation.stale",
            "Диалог или права изменились. Отмените операцию и проверьте историю.",
        )),
        ChangePhase::Confirm(count) => format!(
            "{}: {count}",
            s.t(i18n(
                "rune.chat-panel.messages-in-preview",
                "Сообщений в предварительном просмотре"
            ))
        ),
        ChangePhase::Finishing { .. } => s.t(i18n(
            "rune.chat-panel.waiting-for-the-result",
            "Ожидание результата…",
        )),
    };
    Some(panel().key("sandbox-confirmation").w_full().padding(10.0).gap(6.0).border(1.0,c(DANGER))
        .child(label(title,13.0,700.0,TEXT)).child(sk::hint(detail))
        .children(matches!(flow.kind,ChangeKind::Hide(_)).then(||sk::hint(if s.group_mode(){s.t(i18n("rune.chat-panel.the-message-is-hidden-for", "Сообщение скрывается для участников текущего диалога. Исходное событие сохраняется."))}else{s.t(i18n("rune.chat-panel.the-message-is-hidden-only", "Сообщение скрывается только для выбранного персонажа. Исходное событие сохраняется."))})))
        .child(row().gap(8.0).child(spacer())
            .child(sk::button_enabled("sandbox-change-abort",s.t(i18n("rune.chat-panel.cancel", "Отмена")),None,false,!matches!(flow.phase,ChangePhase::Finishing{..}), |visual| visual.h(32.0)).on_press(move |s: &mut State|s.chat_decide_change_at(binding, false)).build())
            .child(sk::button_enabled("sandbox-change-confirm",s.t(i18n("rune.conversation.confirm", "Подтвердить")),None,true,s.can_confirm_change(flow), |visual| visual.h(32.0)).on_press(move |s: &mut State|s.chat_decide_change_at(binding, true)).build())))
}

pub fn view(s: &State) -> El {
    let mut layer = Vec::new();
    let page = col()
        .key("page-sandbox")
        .w_full()
        .h_full()
        .fill(c(BACKGROUND))
        .px(24.0)
        .py(14.0)
        .gap(6.0)
        .items_center();
    if s.personal.active {
        let page = page.child(personal::page(s, &mut layer));
        inspector::overlay(s, &mut layer);
        super::super::sandbox_diagnostics::overlay(s, &mut layer);
        return rune_kit::root(super::super::shell(s, page), layer);
    }
    let empty = is_empty_conversation(s);
    let centered = empty
        && !s.all_mitas_history()
        && !s.game_history_read_only()
        && s.media_idle()
        && s.staged_file().is_none();
    let header = header_bar(s, &mut layer);
    let chat=col().key("sandbox-chat-host").w_full().max_w(CHAT_WIDTH).grow(1.0).min_w(0.0).min_h(0.0).gap(10.0).items_center()
        .child(chat_history(s,empty,centered))
        .children(request_progress::game_status(s))
        .children(confirmation(s))
        .child(sk::operation_feedback("sandbox-operation-feedback", s.group_action_error().or_else(|| error_message(s)).map(|error| (error.to_owned(), DANGER))))
        .children(s.game_history_read_only().then(|| label(s.t(i18n("rune.conversation.game-readonly", "Игровая история доступна только для чтения. Режим задаёт Unity. Выбор персонажа меняет только просмотр.")), 12.0, 500.0, MUTED).wrap()))
        .children(super::super::game_generation::status(s))
        .children((s.all_mitas_history() && !s.game_history_read_only()).then(|| label(s.t(i18n("rune.conversation.choose-mita", "Чтобы написать сообщение, выберите Миту в списке сверху.")), 14.0, 500.0, MUTED).key("sandbox-choose-mita").wrap()))
        .children((!s.all_mitas_history() && !s.game_history_read_only()).then(|| composer(s)))
        .children(centered.then(||el().key("sandbox-empty-bottom-space").grow(1.0).min_h(0.0)));
    attachments(s, &mut layer);
    inspector::overlay(s, &mut layer);
    super::super::sandbox_diagnostics::overlay(s, &mut layer);
    messages::menu_overlay(s, &mut layer);
    messages::edit_dialog(s, &mut layer);
    messages::image_dialog(s, &mut layer);
    let scope = s.chat_surface_stamp();
    let page = page
        .on_layout_tx(move |s: &mut State, _, tx| {
            if s.chat_surface_current(scope) && s.set_sandbox_media_scale(tx.scale()) {
                s.queue_thumbnail();
            } else {
                tx.live_only();
            }
        })
        .child(header)
        .child(chat);
    rune_kit::root(super::super::shell_with_footer(s, page, None), layer)
}

fn empty_conversation(s: &State, centered: bool) -> El {
    if s.all_mitas_history() || s.game_history_read_only() {
        return col()
            .key("sandbox-empty-state")
            .w_full()
            .grow(1.0)
            .center()
            .child(label(
                s.t(i18n("rune.conversation.empty", "История пуста")),
                14.0,
                450.0,
                MUTED,
            ));
    }
    let selected = s.selection.map(|selection| selection.character);
    let name = inspector::roster_name(s);
    let portrait = if s.group_mode() {
        inspector::roster_avatars(s, 68.0)
    } else {
        el().size(82.0, 82.0)
            .radius(41.0)
            .fill(c(ACCENT_SOFT))
            .border(1.0, c(ACCENT_BORDER))
            .center()
            .children(selected.map(|id| character_avatar(s, id, 72.0)))
    };
    let voice_enabled = s
        .settings
        .as_ref()
        .is_some_and(|v| v.values.speech.asr.enabled);
    let layout = col()
        .key("sandbox-empty-state")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .items_center()
        .gap(9.0)
        .padding(8.0);
    let layout = if centered {
        layout.justify_end().pb(14.0)
    } else {
        layout.justify_center()
    };
    layout
        .child(portrait)
        .child(label(name, 23.0, 700.0, TEXT))
        .child(label(
            s.t(i18n(
                "rune.chat-panel.start-a-conversation",
                "Начните разговор",
            )),
            14.0,
            450.0,
            MUTED,
        ))
        .child(
            label(
                if voice_enabled {
                    s.t(i18n(
                        "rune.chat-panel.write-a-message-or-use",
                        "Напишите сообщение или воспользуйтесь голосовым вводом.",
                    ))
                } else {
                    s.t(i18n(
                        "rune.chat-panel.write-a-message-to-start",
                        "Напишите сообщение, чтобы начать диалог.",
                    ))
                },
                12.0,
                400.0,
                SUBTLE,
            )
            .wrap(),
        )
}

fn is_empty_conversation(s: &State) -> bool {
    s.chat().conversation().snapshot().is_some_and(|snapshot| {
        (s.chat()
            .conversation()
            .history()
            .visible_len(show_system(s), snapshot.hardcore && !s.all_mitas_history())
            == 0
            || s.hidden_chat_through().is_some_and(|through| {
                snapshot
                    .messages
                    .last()
                    .is_some_and(|message| message.sequence <= through)
            }))
            && request_progress::pending_replies(s).next().is_none()
            && (s.all_mitas_history()
                || (s.chat().conversation().request_visual().is_none()
                    && snapshot
                        .group
                        .as_ref()
                        .and_then(|g| g.turn.as_ref())
                        .is_none_or(|t| !t.busy())))
    })
}

fn chat_history(s: &State, empty: bool, centered: bool) -> El {
    if empty {
        return col()
            .key("chat-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(empty_conversation(s, centered));
    }
    let binding = s.chat_surface_stamp();
    let mut host = col()
        .key(format!(
            "sandbox-history-{}-{}",
            s.chat()
                .conversation()
                .snapshot()
                .map_or(uuid::Uuid::nil(), |v| v.selection.branch_id.0),
            s.chat()
                .conversation()
                .snapshot()
                .map_or(0, |v| v.selection.generation)
        ))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .clip_rounded(0.0)
        .child(
            col()
                .key("chat-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: true })
                .scroll_anchor()
                .scroll_fade(ScrollFade::strength(28.0).with_end(ScrollFade::strength(12.0)))
                .scroll_margin(28.0)
                .on_at_bottom_if(move |s: &mut State, at| s.sandbox_scroll_observed(binding, at))
                .child(messages(s)),
        );
    if !s.sandbox_at_bottom() {
        let scope = action_scope(s);
        host = host.child(
            icon_button(
                "sandbox-jump-latest",
                s.t(i18n(
                    "rune.chat-panel.jump-to-latest",
                    "К последнему сообщению",
                )),
                '\u{f107}',
                36.0,
                true,
                false,
            )
            .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                if scope(s) {
                    tx.scroll_to_bottom("chat-scroll")
                } else {
                    tx.live_only()
                }
            })
            .build()
            .pin(None, None, Some(12.0), Some(12.0))
            .fill(c(CONTROL))
            .border(1.0, c(BORDER)),
        );
    }
    host
}

fn show_system(s: &State) -> bool {
    s.settings
        .as_ref()
        .is_none_or(|v| v.values.interface.chat_presentation.show_system_messages)
}

fn history_row(s: &State, show: bool, selected: bool, index: usize) -> El {
    use super::super::features::chat::HistoryRowKind;
    let row = s
        .chat()
        .conversation()
        .history()
        .visible_row(show, selected, index);
    let snapshot = s
        .chat()
        .conversation()
        .snapshot()
        .expect("virtual history requires an accepted snapshot");
    let message = &snapshot.messages[row.message];
    debug_assert_eq!(row.event, message.event_id);
    match row.kind {
        HistoryRowKind::Message => messages::lazy_view(s, snapshot, message),
        HistoryRowKind::Participants => {
            let set = &snapshot.participants[&row.event];
            let active = s.chat().conversation().history().last_marker == Some(row.event)
                && s.chat_roster().is_some_and(|roster| {
                    roster
                        .audience(neuromita::timeline::conversation::ConversationSpeaker::Player)
                        .participants
                        == *set
                });
            participants::marker(s, row.key.to_owned(), set, active)
        }
    }
}

fn messages(s: &State) -> El {
    let mut list = col()
        .key("chat-messages")
        .gap(MESSAGE_GAP)
        .w_full()
        .py(12.0)
        .px(6.0);
    if let Some(snapshot) = s.chat().conversation().snapshot() {
        let show = show_system(s);
        let history = s.chat().conversation().history();
        let selected = snapshot.hardcore && !s.all_mitas_history();
        let cutoff = s.hidden_chat_through();
        let hidden = cutoff.map_or(0, |through| {
            history.row_count_through(show, &snapshot.messages, through, selected)
        });
        let count = history.visible_len(show, selected) - hidden;
        if count > 0 {
            list = list.child(
                col()
                    .key("chat-message-rows")
                    .w_full()
                    .gap(MESSAGE_GAP)
                    .growth(rune::GrowthSpec::default())
                    .virtual_rows(
                        count,
                        72.0,
                        move |s: &State, index| {
                            s.chat()
                                .conversation()
                                .history()
                                .visible_row(show, selected, hidden + index)
                                .key
                                .into()
                        },
                        move |s: &State, index| history_row(s, show, selected, hidden + index),
                    )
                    .virtual_rows_version((history.version(show), selected, cutoff, hidden))
                    .virtual_rows_append_only(),
            );
        }
        list = list.children(request_progress::game_texts(s));
        if s.sandbox_live()
            && let Some(progress) = request_progress::view(s, snapshot)
        {
            let mut host = col().key("sandbox-request-growth").w_full();
            if s.chat().conversation().streaming_content().is_some() {
                host = host.growth(rune::GrowthSpec::default());
            }
            list = list.child(host.child(progress));
        }
    } else {
        list = list.child(body(s.t(strings::chat_wait())));
    }
    list
}

fn media_controls(s: &State, composer: &crate::desktop::state::ChatComposerRead<'_>) -> Option<El> {
    let file = s.staged_file();
    let has_status = s.capture_view().is_some_and(|v| !v.status.is_empty());
    if file.is_none() && !s.capture_busy() && !s.has_capture_preview() && !has_status {
        return None;
    }
    let idle = s.media_idle();
    let mut group = col().key("sandbox-media").w_full().gap(6.0);
    if let Some(file) = file {
        let scope = s.chat_surface_stamp();
        let id = file.id;
        let name = std::path::Path::new(&file.path)
            .file_name()
            .and_then(|v| v.to_str())
            .unwrap_or(&file.path);
        let mut icon = el()
            .size(34.0, 28.0)
            .radius(5.0)
            .clip_rounded(5.0)
            .fill(c(CONTROL))
            .center();
        if let Some(image) = file
            .preview
            .as_ref()
            .filter(|v| v.is_ready() && v.error().is_none())
        {
            icon = icon.pixels_fit(image.pixels(), SurfaceFit::Fit);
        } else {
            icon = icon.child(sk::glyph('\u{f15b}', 13.0, ICON));
        }
        group = group.child(
            row()
                .key("sandbox-file-staged")
                .items_center()
                .gap(8.0)
                .child(icon)
                .child(
                    label(name, 12.0, 500.0, TEXT)
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                )
                .child(
                    icon_button(
                        "sandbox-file-discard",
                        s.t(i18n("rune.chat-panel.remove-file", "Убрать файл")),
                        '\u{f00d}',
                        28.0,
                        idle,
                        false,
                    )
                    .on_press(move |s: &mut State| s.discard_staged_file(scope, id))
                    .build(),
                ),
        );
    }
    if file.is_none() && (s.capture_busy() || s.has_capture_preview() || has_status) {
        group = group.child(capture_panel(s, composer));
    }
    Some(
        col()
            .key("sandbox-media-scroll")
            .w_full()
            .max_h(180.0)
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .child(group),
    )
}

fn capture_panel(s: &State, composer: &crate::desktop::state::ChatComposerRead<'_>) -> El {
    let (open, images) = s.capture_preview_read();
    let mut panel = col().key("sandbox-capture").w_full().gap(6.0);
    let live = s.sandbox_live();
    let scope = action_scope(s);
    let action_revision = s.capture_action_revision();
    if s.capture_busy() {
        panel = panel.child(
            row()
                .key("sandbox-capture-busy")
                .items_center()
                .gap(8.0)
                .child(body(s.t(i18n(
                    "rune.chat-panel.capture-in-progress",
                    "Захват выполняется…",
                ))))
                .child(spacer())
                .child(
                    icon_button(
                        "sandbox-capture-cancel",
                        s.t(i18n("rune.chat-panel.cancel-snapshot", "Отменить снимок")),
                        '\u{f00d}',
                        28.0,
                        live && !composer.pending,
                        false,
                    )
                    .on_press(move |s: &mut State| {
                        if scope(s) && s.capture_busy() {
                            s.discard_capture_at(action_revision)
                        }
                    })
                    .build(),
                ),
        );
    }
    if let Some(id) = s.capture_view().and_then(|view| view.preview_id) {
        let title = s.t(i18n("rune.chat-panel.snapshot", "Снимок"));
        let binding = s.capture_preview_binding();
        let stamp = s.chat_surface_stamp();
        let trigger = rune_kit::headless::Button::new(
            row()
                .key("sandbox-capture-preview-toggle")
                .grow(1.0)
                .min_w(0.0)
                .h(32.0)
                .gap(8.0)
                .items_center()
                .px(5.0)
                .radius(7.0)
                .hover_fill(c(CONTROL))
                .child(message_media::album_icon(images.len(), Some(images)))
                .child(label(&title, 12.0, 550.0, TEXT).grow(1.0).truncate())
                .child(sk::glyph(
                    if open { '\u{f077}' } else { '\u{f078}' },
                    10.0,
                    MUTED,
                )),
        )
        .label(title)
        .expanded(open)
        .on_press(move |s: &mut State| {
            s.capture_preview_toggle(stamp, action_revision, id, binding)
        })
        .build();
        panel = panel.child(
            row()
                .key("sandbox-capture-preview-header")
                .w_full()
                .gap(4.0)
                .items_center()
                .child(trigger)
                .child(
                    icon_button(
                        "sandbox-capture-discard",
                        s.t(i18n("rune.chat-panel.discard-snapshot", "Убрать снимок")),
                        '\u{f00d}',
                        28.0,
                        live && !composer.pending,
                        false,
                    )
                    .on_press(move |s: &mut State| {
                        if scope(s) && s.capture_view().and_then(|v| v.preview_id) == Some(id) {
                            s.discard_capture_at(action_revision)
                        }
                    })
                    .build(),
                ),
        );
        if open {
            let thumbnails =
                row()
                    .gap(6.0)
                    .children(images.iter().enumerate().map(|(i, image)| {
                        let item = el()
                            .key(format!("sandbox-capture-preview-{i}"))
                            .size(120.0, 78.0)
                            .radius(6.0)
                            .fill(c(CONTROL))
                            .clip_rounded(6.0);
                        if image.error().is_some() {
                            item.center().child(label(
                                s.t(i18n("rune.chat-panel.jpeg-error", "Ошибка JPEG")),
                                11.0,
                                500.0,
                                DANGER,
                            ))
                        } else {
                            item.pixels_fit(image.pixels(), SurfaceFit::Fit)
                        }
                    }));
            panel = panel.child(
                row()
                    .key("sandbox-capture-preview-scroll")
                    .w_full()
                    .scroll_x()
                    .child(thumbnails),
            );
        }
    }
    if let Some(status) = s
        .capture_view()
        .map(|view| view.status.as_str())
        .filter(|status| !status.is_empty())
    {
        panel = panel.child(
            label(status, 12.0, 500.0, DANGER)
                .wrap()
                .key("sandbox-capture-status"),
        );
        if s.media_idle() && !composer.editor.text.trim().is_empty() {
            panel = panel.child(
                label(
                    s.t(i18n(
                        "rune.chat-panel.you-can-send-the-text",
                        "Можно отправить текст без снимка.",
                    )),
                    11.0,
                    400.0,
                    MUTED,
                )
                .key("sandbox-capture-text-hint"),
            );
        }
    }
    panel
}
