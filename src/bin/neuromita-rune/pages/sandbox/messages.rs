//! PyQt MessageWidget, BubbleFrame and StructuredOutputPanel presentation.
use super::{character_avatar, letter_avatar, message_media};
use crate::desktop::{
    sandbox_messages::{MessageMenuIntent, MessageScope, segments, speech_groups},
    settings_kit as sk,
    state::State,
    strings,
    theme::*,
};
use neuromita::localization::i18n;
use neuromita::{
    character::{CharacterId, character_definition},
    presentation::ConversationSnapshot,
    settings::StructuredDisplayMode,
    timeline::domain::{MessageRole, ProjectedMessage, TimelineMessagePart, parse_message_content},
};
use rune::{El, LineCap, Path, ScrollSpec, Shape, SurfaceFit, TextStyle, col, el, row, text_input};
use rune_kit::{Dialog, MenuItem, context_menu};

const AVATAR: f32 = 36.0;
const TAIL: f32 = 8.0;
pub(super) fn bubble_limit(s: &State, node: El, padding: f32) -> El {
    let width = s.settings.as_ref().map_or(600, |v| {
        v.values.interface.chat_presentation.max_bubble_width
    });
    if width == 0 {
        node
    } else {
        node.max_w((f32::from(width) - padding).max(0.0))
    }
}

#[derive(Clone, Copy)]
struct Palette {
    background: &'static str,
    border: &'static str,
    text: &'static str,
    name: &'static str,
    time: &'static str,
    avatar: &'static str,
}

fn palette(role: MessageRole) -> Palette {
    match role {
        MessageRole::User => Palette {
            background: "#27364BEF",
            border: "#7C9CC361",
            text: "#F1F5FC",
            name: "#C7DBF8",
            time: "#B9C9E0A0",
            avatar: "#485D7A",
        },
        MessageRole::Assistant => Palette {
            background: "#2E1834F4",
            border: "#FF84BF46",
            text: "#F3EAF3",
            name: "#FF8FC8",
            time: "#FFFFFF6B",
            avatar: "#FF9CD2",
        },
        MessageRole::System => Palette {
            background: "#FFFFFF0D",
            border: "#FFFFFF1E",
            text: "#C7CCDC",
            name: "#9AA1B8",
            time: "#FFFFFF6B",
            avatar: "#9AA1B8",
        },
    }
}

fn bubble_shape([w, h]: [f32; 2], role: MessageRole, last: bool) -> Shape {
    let left = role == MessageRole::Assistant;
    let right = role == MessageRole::User;
    let x = if left { TAIL } else { 0.0 } + 0.5;
    let end = w - if right { TAIL } else { 0.0 } - 0.5;
    let y = 0.5;
    let bottom = h - 0.5;
    let r = 12.0f32
        .min(((end - x) / 2.0).max(0.0))
        .min(((bottom - y) / 2.0).max(0.0));
    if end <= x || bottom <= y {
        return Shape::new();
    }
    let mut path = Path::new()
        .move_to([x + r, y])
        .line_to([end - r, y])
        .quad_to([end, y], [end, y + r]);
    if right && last {
        path = path
            .line_to([end, bottom - 12.0])
            .line_to([w - 0.5, bottom])
            .line_to([end, bottom]);
    } else {
        path = path
            .line_to([end, bottom - r])
            .quad_to([end, bottom], [end - r, bottom]);
    }
    if left && last {
        path = path
            .line_to([x, bottom])
            .line_to([0.5, bottom])
            .line_to([x, bottom - 12.0]);
    } else {
        path = path
            .line_to([x + r, bottom])
            .quad_to([x, bottom], [x, bottom - r]);
    }
    let path = path.line_to([x, y + r]).quad_to([x, y], [x + r, y]).close();
    let colors = palette(role);
    Shape::new()
        .fill_path(&path, c(colors.background))
        .stroke_path(&path, 1.0, LineCap::Butt, c(colors.border))
}

pub(super) fn font(s: &State) -> f32 {
    s.settings
        .as_ref()
        .map_or(14.0, |v| v.values.interface.font_size as f32)
}

fn character_name(s: &State, id: &str) -> String {
    CharacterId::parse(id)
        .map(|id| s.t(character_definition(id).name))
        .unwrap_or_else(|| id.to_owned())
}

fn sender(s: &State, snapshot: &ConversationSnapshot, message: &ProjectedMessage) -> String {
    if message.fields.contains_key("tv_observation") {
        return s.t(i18n("rune.media.tv", "Телевизор"));
    }
    if message
        .fields
        .get("provenance")
        .is_some_and(|p| p["source"] == "mita_camera")
    {
        return s.t(i18n("rune.media.camera", "Камера Миты"));
    }
    if message.role == MessageRole::System {
        return s.t(i18n("rune.messages.system", "ⓘ Система"));
    }
    match message.speaker.as_deref() {
        Some("player") => s.t(strings::chat_you()),
        Some(name) => character_name(s, name),
        None if message.role == MessageRole::Assistant => {
            s.t(character_definition(snapshot.character).name)
        }
        None => s.t(strings::chat_you()),
    }
}

fn avatar(
    s: &State,
    snapshot: &ConversationSnapshot,
    message: &ProjectedMessage,
    name: &str,
    visible: bool,
) -> El {
    if !visible {
        return el().size(AVATAR, AVATAR);
    }
    let id = message
        .speaker
        .as_deref()
        .and_then(CharacterId::parse)
        .or_else(|| {
            (message.role == MessageRole::Assistant && message.speaker.is_none())
                .then_some(snapshot.character)
        });
    let face = if let Some(id) = id {
        character_avatar(s, id, AVATAR)
    } else {
        letter_avatar(name, AVATAR, palette(message.role).avatar, "#F1F5FC")
    };
    face.key(format!("sandbox-avatar-{}", message.event_id.0))
}

fn timestamp(s: &State, message: &ProjectedMessage) -> Option<(String, String)> {
    if s.settings
        .as_ref()
        .is_some_and(|v| !v.values.interface.chat_presentation.show_timestamps)
        || message.role == MessageRole::System
        || message.occurred_at_unix_ms == 0
    {
        return None;
    }
    crate::desktop::message_time::format_timestamp(
        message.occurred_at_unix_ms,
        s.message_timezone(),
    )
}

fn attachments(s: &State, message: &ProjectedMessage) -> Vec<El> {
    let Some(parts) = message
        .fields
        .get("content")
        .and_then(|v| parse_message_content(v).ok())
    else {
        return Vec::new();
    };
    parts
        .into_iter()
        .enumerate()
        .filter_map(|(i, part)| {
            let (icon, kind, asset) = match part {
                TimelineMessagePart::Image { .. } => return None,
                TimelineMessagePart::Audio { asset } => {
                    ('\u{f001}', s.t(i18n("rune.messages.audio", "Аудио")), asset)
                }
                TimelineMessagePart::File { asset } => {
                    ('\u{f15b}', s.t(i18n("rune.messages.file", "Файл")), asset)
                }
                TimelineMessagePart::Text { .. } => return None,
            };
            let bytes = asset.size;
            let size = if bytes < 1024 {
                format!("{bytes} B")
            } else if bytes < 1024 * 1024 {
                format!("{:.1} KiB", bytes as f64 / 1024.0)
            } else {
                format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
            };
            let chip = row()
                .key(format!("sandbox-attachment-{}-{i}", message.event_id.0))
                .w_fit()
                .min_w(0.0)
                .min_h(28.0)
                .px(8.0)
                .py(4.0)
                .gap(6.0)
                .items_center()
                .radius(7.0)
                .fill(c("#00000026"))
                .border(1.0, c("#FFFFFF30"))
                .child(sk::glyph(icon, 12.0, palette(message.role).text))
                .child(
                    label(
                        format!("{kind} · {size}"),
                        11.0,
                        550.0,
                        palette(message.role).text,
                    )
                    .wrap(),
                );
            Some(chip)
        })
        .collect()
}

fn bubble(
    s: &State,
    snapshot: &ConversationSnapshot,
    message: &ProjectedMessage,
    index: usize,
    last: bool,
    name: String,
    text: String,
) -> El {
    let id = message.event_id;
    let key = id.0;
    let images = if last {
        message_media::images(message)
    } else {
        Vec::new()
    };
    let extras = if last {
        attachments(s, message)
    } else {
        Vec::new()
    };
    let series_only = text.is_empty() && images.len() > 1 && extras.is_empty();
    let mut card = if series_only {
        message_media::series_card(s, snapshot, message, images.clone())
            .key(format!("sandbox-bubble-{key}-{index}"))
    } else {
        text_card(s, message, index, last, &name, &text)
    };
    if last {
        if images.len() == 1 {
            card = card.child(message_media::tile(
                s,
                snapshot,
                images.into_iter().next().unwrap(),
                false,
            ));
        }
        card = card
            .children(extras)
            .children(time_label(s, message, index));
    }
    let scope = MessageScope::new(s, snapshot);
    let menu_key = format!("sandbox-message-menu-{key}-{index}");
    let menu_text = if message.fields.contains_key("tv_observation") {
        message.content.clone()
    } else {
        text
    };
    card = card
        .focusable(true)
        .on_secondary_press(move |s: &mut State, point, _| {
            s.message_menu_open(scope, id, index, point, &menu_text, last);
        });
    let card = bubble_limit(
        s,
        context_menu(menu_key, card, None)
            .build_trigger(&sk::form_kit())
            .shrink()
            .min_w(0.0),
        0.0,
    );
    message_line(s, snapshot, message, &name, last, card)
}

fn text_card(
    s: &State,
    message: &ProjectedMessage,
    index: usize,
    last: bool,
    name: &str,
    text: &str,
) -> El {
    let role = message.role;
    let key = message.event_id.0;
    let size = font(s);
    let colors = palette(role);
    col()
        .key(format!("sandbox-bubble-{key}-{index}"))
        .w_fit()
        .shrink()
        .min_w(0.0)
        .min_h(AVATAR)
        .pl(12.0
            + if role == MessageRole::Assistant {
                TAIL
            } else {
                0.0
            })
        .pr(12.0 + if role == MessageRole::User { TAIL } else { 0.0 })
        .py(8.0)
        .gap(2.0)
        .shape_with(move |size, _| bubble_shape(size, role, last))
        .child(label(name, (size - 2.0).max(8.0), 700.0, colors.name).wrap())
        .children((!text.is_empty()).then(|| {
            label(text, size, 400.0, colors.text)
                .wrap()
                .selectable(true)
        }))
}

fn time_label(s: &State, message: &ProjectedMessage, index: usize) -> Option<El> {
    let colors = palette(message.role);
    let size = font(s);
    let key = message.event_id.0;
    timestamp(s, message).map(|(time, full)| {
        row()
            .key(format!("sandbox-message-timestamp-{key}-{index}"))
            .w_full()
            .justify_end()
            .child(label(time, (size - 3.0).max(7.0), 400.0, colors.time).help(full))
    })
}

pub(super) fn personal(
    s: &State,
    snapshot: &ConversationSnapshot,
    message: &ProjectedMessage,
) -> El {
    let name = sender(s, snapshot, message);
    let card = bubble_limit(
        s,
        text_card(s, message, 0, true, &name, &message.content).children(time_label(s, message, 0)),
        0.0,
    );
    message_line(s, snapshot, message, &name, true, card)
}

fn message_line(
    s: &State,
    snapshot: &ConversationSnapshot,
    message: &ProjectedMessage,
    name: &str,
    last: bool,
    card: El,
) -> El {
    let role = message.role;
    let mut line = row().w_full().gap(8.0).items_end().py(3.0);
    match role {
        MessageRole::Assistant => {
            line = line
                .child(avatar(s, snapshot, message, name, last))
                .child(card)
                .child(spacer());
        }
        MessageRole::User => {
            line = line
                .child(spacer())
                .child(card)
                .child(avatar(s, snapshot, message, name, last));
        }
        MessageRole::System => {
            line = line.child(spacer()).child(card).child(spacer());
        }
    }
    line
}

pub(super) fn view(s: &State, snapshot: &ConversationSnapshot, message: &ProjectedMessage) -> El {
    let name = sender(s, snapshot, message);
    let data = segments(message);
    let groups = data.as_deref().map(speech_groups).unwrap_or_default();
    let mut root = col()
        .key(message.event_id.0.to_string())
        .w_full()
        .gap(0.0)
        .min_w(0.0)
        .transition(rune::Transition::offset(0.0, 6.0).combined(rune::Transition::opacity()));
    if groups.len() > 1 {
        for (i, group) in groups.iter().enumerate() {
            let speaker = if group.target.eq_ignore_ascii_case("player")
                || message
                    .speaker
                    .as_deref()
                    .is_some_and(|id| id.eq_ignore_ascii_case(&group.target))
            {
                name.clone()
            } else {
                format!("{name} → {}", character_name(s, &group.target))
            };
            root = root.child(bubble(
                s,
                snapshot,
                message,
                i,
                i + 1 == groups.len(),
                speaker,
                group.text.clone(),
            ));
        }
    } else {
        let text = if let Some(tv) = message.fields.get("tv_observation") {
            let time = tv["time_seconds"].as_f64().unwrap_or_default();
            let title = tv["title"].as_str().unwrap_or_default();
            let author = tv["author"].as_str().unwrap_or_default();
            let subtitles = tv["subtitles"].as_str().unwrap_or_default();
            [
                title.to_owned(),
                format!(
                    "{author} · {:.1} {}",
                    time,
                    s.t(i18n("rune.media.seconds", "с"))
                ),
                subtitles.to_owned(),
            ]
            .into_iter()
            .filter(|part| !part.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n")
        } else if let Some(camera) = message
            .fields
            .get("provenance")
            .filter(|p| p["source"] == "mita_camera")
        {
            if camera["mode"] == "continuous" {
                s.t(i18n("rune.media.continuous", "Кадры непрерывного захвата"))
            } else {
                s.t(i18n("rune.media.on-demand", "Снимок по запросу"))
            }
        } else {
            message.content.clone()
        };
        root = root.child(bubble(s, snapshot, message, 0, true, name, text));
    }
    let images = message_media::images(message);
    if images.len() > 1
        && (groups.len() > 1 || !message.content.is_empty() || !attachments(s, message).is_empty())
    {
        root = root.child(message_media::series(s, snapshot, message, images));
    }
    let mode = s.settings.as_ref().map_or(StructuredDisplayMode::Off, |v| {
        v.values.interface.structured_display
    });
    if mode != StructuredDisplayMode::Off && message.role == MessageRole::Assistant {
        root = root.child(structured(s, snapshot, message, mode));
    }
    root
}

/// The lazy row only owns the trigger. The one active context menu belongs to
/// the window's overlay layer, outside the clipped virtual scrollport.
pub(super) fn menu_overlay(s: &State, layer: &mut Vec<El>) {
    if let Some((binding, branch, message)) = s.message_record_read() {
        Dialog::new(
            "sandbox-record",
            s.t(i18n("rune.media.timeline", "Запись Timeline")),
        )
        .open(true)
        .width(820.0)
        .height(560.0)
        .on_close(move |s: &mut State| s.message_record_close(binding))
        .child(
            crate::desktop::timeline_record::detail(s, branch, message)
                .grow(1.0)
                .min_h(0.0),
        )
        .build(&sk::form_kit(), layer);
    }
    let Some(read) = s.message_menu_read() else {
        return;
    };
    let binding = read.binding;
    let menu_key = format!("sandbox-message-menu-{}-{}", read.event.0, read.index);
    let mut menu = context_menu(menu_key, el(), Some(read.point))
        .min_width(190.0)
        .on_close(move |s: &mut State| {
            s.message_menu_intent(binding, MessageMenuIntent::Close);
        })
        .item(
            MenuItem::new(s.t(i18n("rune.messages.copy-all", "Копировать всё")))
                .key("sandbox-message-copy")
                .on_select_tx(move |s: &mut State, tx| {
                    if let Some(text) = s.message_menu_intent(
                        binding,
                        MessageMenuIntent::Copy(read.copy_text.clone()),
                    ) {
                        tx.copy(text);
                    }
                }),
        );
    menu = menu.item(
        MenuItem::new(s.t(i18n("rune.media.timeline", "Запись Timeline")))
            .key("sandbox-message-record")
            .on_select(move |s: &mut State| {
                s.message_menu_intent(binding, MessageMenuIntent::Record);
            }),
    );
    if let Some(stopping) = read.replaying {
        let label = if stopping {
            s.t(i18n("rune.messages.stop-replay", "Остановить озвучку"))
        } else {
            s.t(i18n("rune.messages.replay-voice", "Озвучить ещё раз"))
        };
        menu = menu.item(
            MenuItem::new(label)
                .key("sandbox-message-replay-voice")
                .on_select(move |s: &mut State| {
                    s.message_menu_intent(binding, MessageMenuIntent::ReplayVoice(stopping));
                }),
        );
    }
    if let Some(request) = read.diagnostic_request {
        use crate::desktop::sandbox_diagnostics::Section;
        menu = menu
            .item(
                MenuItem::new(s.t(i18n("rune.media.request", "Контекст запроса")))
                    .key("sandbox-message-context")
                    .on_select(move |s: &mut State| {
                        s.message_menu_intent(
                            binding,
                            MessageMenuIntent::Diagnostics(request, Section::Prompt),
                        );
                    }),
            )
            .item(
                MenuItem::new(s.t(i18n("rune.media.response", "Контекст ответа")))
                    .key("sandbox-message-response")
                    .on_select(move |s: &mut State| {
                        s.message_menu_intent(
                            binding,
                            MessageMenuIntent::Diagnostics(request, Section::Response),
                        );
                    }),
            )
            .item(
                MenuItem::new(s.t(i18n("rune.media.tokens", "Расход токенов")))
                    .key("sandbox-message-usage")
                    .on_select(move |s: &mut State| {
                        s.message_menu_intent(
                            binding,
                            MessageMenuIntent::Diagnostics(request, Section::Usage),
                        );
                    }),
            )
            .item(
                MenuItem::new(s.t(i18n("rune.media.retrieval", "RAG и память")))
                    .key("sandbox-message-retrieval")
                    .on_select(move |s: &mut State| {
                        s.message_menu_intent(
                            binding,
                            MessageMenuIntent::Diagnostics(request, Section::Retrieval),
                        );
                    }),
            );
    }
    if read.can_edit {
        menu = menu.item(
            MenuItem::new(s.t(i18n("rune.messages.edit", "Редактировать")))
                .key("sandbox-message-edit")
                .on_select(move |s: &mut State| {
                    s.message_menu_intent(binding, MessageMenuIntent::Edit);
                }),
        );
    }
    if read.can_hide {
        menu = menu.item(
            MenuItem::new(s.t(i18n("rune.media.hide", "Скрыть из истории")))
                .key("sandbox-message-delete")
                .on_select(move |s: &mut State| {
                    s.message_menu_intent(binding, MessageMenuIntent::Hide);
                }),
        );
    }
    menu.build_overlay(&sk::form_kit(), layer);
}

/// Rows without decoded-image dependencies can reuse the complete native memo.
/// Keep image handles out of memo storage: viewport visibility and the bounded
/// thumbnail owner, not a retained tree, control the lifetime of those pixels.
pub(super) fn lazy_view(
    s: &State,
    snapshot: &ConversationSnapshot,
    message: &ProjectedMessage,
) -> El {
    let raw = message.fields.get("content");
    if raw
        .and_then(serde_json::Value::as_array)
        .is_some_and(|parts| {
            parts
                .iter()
                .any(|part| part.get("type").and_then(serde_json::Value::as_str) == Some("image"))
        })
    {
        return view(s, snapshot, message);
    }
    let settings = s.settings.as_ref().map(|v| &v.values.interface);
    let mode = settings.map_or(StructuredDisplayMode::Off, |v| v.structured_display);
    let expansion = s.message_expansion(message.event_id, false);
    let expanded = expansion.value();
    let style = (
        font(s).to_bits(),
        settings.map_or(600, |v| v.chat_presentation.max_bubble_width),
        settings.is_none_or(|v| v.chat_presentation.show_timestamps),
        s.locale.as_str(),
        s.message_timezone(),
        mode as u8,
    );
    let scope = (
        snapshot.character,
        snapshot.selection.branch_id.0,
        snapshot.selection.generation,
        s.origin().map(|o| (o.character, o.selection_revision)),
        s.navigation_epoch(),
        s.message_epoch(),
        (message.role == MessageRole::System).then(|| s.system_message_epoch()),
    );
    let content = (
        message.role as u8,
        message.speaker.as_deref(),
        message.content.as_str(),
        message.occurred_at_unix_ms,
        raw.filter(|v| v.is_array()),
        (
            message.fields.get("tv_observation"),
            message.fields.get("provenance"),
        ),
        message.diagnostic_request().map(|id| id.0),
        s.message_reply(message)
            .map(|entry| (entry.ticket, entry.result.is_some())),
        expanded,
        expansion.generation(),
    );
    rune::memo(
        message.event_id.0.to_string(),
        (style, scope, content),
        || view(s, snapshot, message),
    )
}

fn json_section(title: String, json: String, size: f32, key: String) -> El {
    col()
        .key(key)
        .w_full()
        .min_w(0.0)
        .gap(4.0)
        .child(label(title, size, 650.0, "#C4B5FD").wrap())
        .child(
            label(json, size, 400.0, "#9CA3AF")
                .wrap_anywhere()
                .selectable(true)
                .padding(8.0)
                .radius(8.0)
                .fill(c("#00000033"))
                .border(1.0, c("#FFFFFF1A")),
        )
}

fn structured(
    s: &State,
    snapshot: &ConversationSnapshot,
    message: &ProjectedMessage,
    mode: StructuredDisplayMode,
) -> El {
    let id = message.event_id;
    let key = id.0;
    let expansion = s.message_expansion(id, false);
    let expanded = expansion.value();
    let scope = MessageScope::new(s, snapshot);
    let title = s.t(i18n("rune.diagnostics.response", "Ответ модели"));
    let size = (font(s) - 2.0).max(8.0);
    let visual = row()
        .key(format!("sandbox-structured-{key}"))
        .w_full()
        .min_h(26.0)
        .gap(6.0)
        .items_center()
        .focus_ring(2.0, 1.0, c(ACCENT))
        .hover_fill(c(SETTINGS_HEADER_HOVER))
        .radius(6.0)
        .child(sk::glyph(
            if expanded { '\u{f0d7}' } else { '\u{f0da}' },
            11.0,
            "#9CA3AF",
        ))
        .child(label(&title, size, 650.0, "#9CA3AF").wrap());
    let header = rune_kit::headless::Button::new(visual)
        .label(title)
        .expanded(expanded)
        .controls(format!("sandbox-structured-body-{key}"))
        .on_press(move |s: &mut State, tx: &mut rune::Tx| {
            if s.message_structured_toggle(scope, id, mode, expansion) {
                tx.keep_on_screen(format!("sandbox-structured-{key}"));
            } else {
                tx.live_only();
            }
        })
        .build();
    let mut content = bubble_limit(
        s,
        col().w_full().min_w(0.0).shrink().gap(4.0).child(header),
        TAIL,
    );
    if expanded {
        let request = message.diagnostic_request();
        let body = match s
            .message_reply(message)
            .and_then(|entry| entry.result.as_ref())
        {
            Some(Some(text)) => text.clone(),
            None if request.is_some() => s.t(i18n("rune.chat.loading_answer", "Загрузка ответа…")),
            _ => s.t(i18n(
                "rune.chat.missing_answer",
                "Полный ответ модели недоступен в архиве этого запроса.",
            )),
        };
        let detail = json_section(
            s.t(i18n("rune.chat.original_answer", "Исходный ответ")),
            body,
            size,
            format!("sandbox-structured-body-{key}"),
        );
        content = content.child(detail.on_visible(move |s: &mut State, visible, _| {
            if visible {
                s.load_message_reply(scope, id, request, expansion);
            }
        }));
    }
    row()
        .w_full()
        .pl(AVATAR + 16.0)
        .pt(2.0)
        .pb(4.0)
        .child(content)
        .child(spacer())
}

pub(super) fn edit_dialog(s: &State, layer: &mut Vec<El>) {
    let Some(read) = s.message_edit_read() else {
        return;
    };
    let binding = read.binding;
    let expected = read.text.text.clone();
    Dialog::new(
        "sandbox-edit-message",
        s.t(i18n(
            "rune.messages.edit-message",
            "Редактировать сообщение",
        )),
    )
    .open(true)
    .fit()
    .width(560.0)
    .on_close(move |s: &mut State| s.message_edit_close(binding))
    .child(
        col()
            .w_full()
            .padding(12.0)
            .gap(10.0)
            .child(
                col()
                    .w_full()
                    .max_h(220.0)
                    .min_h(64.0)
                    .padding(8.0)
                    .radius(8.0)
                    .fill(c(SETTINGS_FIELD))
                    .border(1.0, c(SETTINGS_BORDER))
                    .scroll(ScrollSpec::default())
                    .child(
                        text_input(read.text, TextStyle::new(font(s), 400.0))
                            .key("sandbox-message-edit-input")
                            .label(s.t(i18n("rune.messages.message-text", "Текст сообщения")))
                            .w_full()
                            .wrap_anywhere()
                            .color(c(TEXT))
                            .on_edit_opt(move |s: &mut State| s.message_edit_at(binding)),
                    ),
            )
            .child(
                row()
                    .gap(8.0)
                    .child(spacer())
                    .child(
                        sk::button(
                            "sandbox-message-edit-cancel",
                            s.t(i18n("rune.messages.cancel", "Отмена")),
                            None,
                            false,
                            std::convert::identity,
                        )
                        .on_press(move |s: &mut State| s.message_edit_close(binding))
                        .build(),
                    )
                    .child(
                        sk::button_enabled(
                            "sandbox-message-edit-save",
                            s.t(i18n("rune.messages.save", "Сохранить")),
                            None,
                            true,
                            read.can_save,
                            std::convert::identity,
                        )
                        .on_press(move |s: &mut State| s.message_edit_save(binding, &expected))
                        .build(),
                    ),
            ),
    )
    .build(&sk::form_kit(), layer);
}

pub(super) fn image_dialog(s: &State, layer: &mut Vec<El>) {
    let Some(preview) = s.message_image_read() else {
        return;
    };
    let binding = preview.binding;
    let body = match preview.result {
        Some(Ok(image)) if image.is_ready() && image.error().is_none() => el()
            .key("sandbox-image-pixels")
            .w_full()
            .h(450.0)
            .pixels_fit(image.pixels(), SurfaceFit::Fit)
            .on_press(move |s: &mut State| s.message_image_close(binding)),
        Some(Ok(image)) if image.error().is_some() => {
            label(image.error().unwrap().to_string(), 13.0, 500.0, DANGER).wrap()
        }
        Some(Err(error)) => label(error, 13.0, 500.0, DANGER).wrap(),
        _ => label(
            s.t(i18n("rune.messages.loading-image", "Загрузка изображения…")),
            13.0,
            500.0,
            MUTED,
        )
        .wrap(),
    };
    Dialog::new(
        "sandbox-image",
        s.t(i18n("rune.messages.image", "Изображение")),
    )
    .open(true)
    .fit()
    .width(900.0)
    .on_close(move |s: &mut State| s.message_image_close(binding))
    .child(
        col()
            .w_full()
            .padding(8.0)
            .shrink()
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .child(body),
    )
    .build(&sk::form_kit(), layer);
}
