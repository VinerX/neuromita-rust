use super::{character_avatar, icon_button};
use crate::desktop::{
    features::{chat::ChangeKind, standard_controls::ControlEdit},
    sandbox_state::{InspectorIntent, InspectorTab, RosterIntent},
    settings_kit as sk,
    state::State,
    theme::*,
};
use neuromita::localization::i18n;
use neuromita::presentation::ChatRoster;
use neuromita::{
    ai_runtime::runtime_status::RuntimePhase,
    audio::controller::SpeechSessionPhase,
    character::{CharacterId, character_definition},
    remote_voice::RemoteVoiceReadiness,
    settings::{HistoryGenerationMode, TtsBackend},
};
use rune::{Align, El, ScrollSpec, Side, col, el, row};

const TABS: [(InspectorTab, &str, char); 4] = [
    (InspectorTab::Session, "session", '\u{f2c2}'),
    (InspectorTab::State, "state", '\u{f21e}'),
    (InspectorTab::Debug, "debug", '\u{f188}'),
    (InspectorTab::Actions, "actions", '\u{f141}'),
];

pub(super) fn trigger(s: &State) -> El {
    let binding = s.inspector_binding();
    let open = s.inspector_read().open;
    icon_button(
        "sandbox-inspector-toggle",
        s.t(i18n(
            "rune.session-panel.context-and-actions",
            "Контекст и действия",
        )),
        '\u{f013}',
        36.0,
        true,
        open,
    )
    .expanded(open)
    .on_press(move |s: &mut State| s.inspector_intent(binding, InspectorIntent::Toggle))
    .build()
}

pub(super) fn overlay(s: &State, layer: &mut Vec<El>) {
    let view = s.inspector_read();
    if !view.open {
        return;
    }
    let binding = s.inspector_binding();
    let close = move |s: &mut State| s.inspector_intent(binding, InspectorIntent::Close);
    use rune_kit::headless::{TabActivation, TabItem, Tabs};
    let tabs = Tabs::new("sandbox-inspector-navigation")
        .label(s.t(i18n(
            "rune.session-panel.session-context",
            "Контекст сессии",
        )))
        .activation(TabActivation::Manual)
        .selected_opt(TABS.iter().position(|(tab, ..)| *tab == view.tab))
        .tablist(
            row()
                .key("sandbox-inspector-tabs")
                .w_full()
                .h(32.0)
                .gap(3.0)
                .items_center(),
        )
        .tabs(TABS.into_iter().map(|(tab, key, _)| {
            let active = view.tab == tab;
            let title = match tab {
                InspectorTab::Session => s.t(i18n("rune.session-panel.session", "Сессия")),
                InspectorTab::State => s.t(i18n("rune.session-panel.state", "Состояние")),
                InspectorTab::Debug => s.t(i18n("rune.session-panel.debug", "Отладка")),
                InspectorTab::Actions => s.t(i18n("rune.session-panel.more", "Ещё")),
            };
            let trigger = row()
                .key(format!("sandbox-inspector-{key}"))
                .grow(1.0)
                .min_w(0.0)
                .h(30.0)
                .radius(7.0)
                .center()
                .focus_ring(2.0, 1.0, c(ACCENT))
                .fill(c(if active { ACCENT_SOFT } else { TRANSPARENT }))
                .hover_fill(c(SETTINGS_BUTTON_HOVER))
                .child(
                    label(
                        title.clone(),
                        12.0,
                        600.0,
                        if active { TEXT } else { MUTED },
                    )
                    .truncate(),
                );
            let item = TabItem::new(key, title).trigger(trigger);
            if active {
                item.controls(format!("sandbox-inspector-scroll-{tab:?}"))
            } else {
                item
            }
        }))
        .on_select(move |s: &mut State, i, _| {
            if let Some((tab, ..)) = TABS.get(i) {
                s.inspector_intent(binding, InspectorIntent::Select(*tab));
            }
        })
        .build_tablist();
    let content = match view.tab {
        InspectorTab::Session => session(s, layer),
        InspectorTab::State => character_state(s),
        InspectorTab::Debug => debug(s),
        InspectorTab::Actions => actions(s),
    };
    layer.push(
        col()
            .key("sandbox-inspector")
            .role("dialog")
            .label(s.t(i18n(
                "rune.session-panel.session-context",
                "Контекст сессии",
            )))
            .w(320.0)
            .max_h(530.0)
            .min_h(0.0)
            .padding(12.0)
            .gap(9.0)
            .radius(14.0)
            .fill(c(PANEL))
            .border(1.0, c(BORDER))
            .shadow(6.0, 24.0, c("#00000066"))
            .child(
                row()
                    .w_full()
                    .items_center()
                    .gap(6.0)
                    .child(label(
                        s.t(i18n(
                            "rune.session-panel.session-context",
                            "Контекст сессии",
                        )),
                        14.0,
                        700.0,
                        TEXT,
                    ))
                    .child(spacer())
                    .child(
                        icon_button(
                            "sandbox-inspector-close",
                            s.t(i18n("rune.session-panel.close", "Закрыть")),
                            '\u{f00d}',
                            28.0,
                            true,
                            false,
                        )
                        .on_press(close)
                        .build(),
                    ),
            )
            .child(tabs)
            .child(divider())
            .child(
                col()
                    .key(format!("sandbox-inspector-scroll-{:?}", view.tab))
                    .role("tabpanel")
                    .labelled_by(format!(
                        "sandbox-inspector-{}",
                        TABS.iter().find(|(tab, ..)| *tab == view.tab).unwrap().1
                    ))
                    .w_full()
                    .max_h(430.0)
                    .shrink()
                    .min_h(0.0)
                    .scroll(ScrollSpec::default())
                    .child(content),
            )
            .focus_return("sandbox-inspector-toggle")
            .modal(true, close)
            .modal_wheel_outside(true)
            .anchored_fit("sandbox-inspector-toggle", Side::Left, Align::Start, 8.0),
    );
}

fn strip(title: String, icon: char, key: &str, content: El) -> El {
    col()
        .key(key)
        .w_full()
        .gap(7.0)
        .child(
            row()
                .items_center()
                .gap(6.0)
                .child(sk::glyph(icon, 12.0, SUBTLE))
                .child(label(title, 12.0, 700.0, MUTED)),
        )
        .child(content)
}

fn field(title: String, value: String) -> El {
    row()
        .w_full()
        .min_h(25.0)
        .gap(8.0)
        .items_center()
        .child(label(title, 12.0, 500.0, MUTED).w(98.0).wrap())
        .child(label(value, 12.0, 550.0, TEXT).grow(1.0).min_w(0.0).wrap())
}

fn action(
    s: &State,
    key: &str,
    title: String,
    icon: Option<char>,
    enabled: bool,
    intent: InspectorIntent,
) -> El {
    let binding = s.inspector_binding();
    sk::button_enabled(key, title, icon, false, enabled, |visual| {
        visual
            .w_full()
            .h(30.0)
            .justify_start()
            .fill(c(TRANSPARENT))
            .border(1.0, c(TRANSPARENT))
    })
    .on_press(move |s: &mut State| {
        if enabled {
            s.inspector_intent(binding, intent);
        }
    })
    .build()
}

pub(super) fn roster_name(s: &State) -> String {
    if s.all_mitas_history() {
        return s.t(i18n("rune.inspector.all", "Все Миты"));
    }
    roster_caption(
        s,
        s.chat_roster()
            .or_else(|| s.selection.map(|v| ChatRoster::single(v.character))),
    )
}

fn roster_caption(s: &State, roster: Option<ChatRoster>) -> String {
    if let Some(roster) = roster.filter(|r| r.is_group()) {
        let count = roster.len();
        let caption = if count <= 4 {
            i18n("rune.session-panel.group-few", "{count} Миты")
        } else {
            i18n("rune.session-panel.group-many", "{count} Мит")
        };
        s.t(caption.arg("count", count.to_string()))
    } else {
        roster
            .and_then(|r| r.members().next())
            .map(|id| s.t(character_definition(id).name))
            .unwrap_or_else(|| "—".into())
    }
}

pub(super) fn roster_avatars(s: &State, size: f32) -> El {
    member_avatars(
        s,
        s.chat_roster()
            .or_else(|| s.selection.map(|v| ChatRoster::single(v.character))),
        size,
    )
}

fn member_avatars(s: &State, roster: Option<ChatRoster>, size: f32) -> El {
    let members: Vec<_> = roster.into_iter().flat_map(ChatRoster::members).collect();
    let shown = members.len().min(3);
    let shift = size * 0.62;
    let mut group = el().size(
        if shown == 0 {
            size
        } else {
            size + shift * (shown - 1) as f32
        },
        size,
    );
    for (i, id) in members.into_iter().take(shown).enumerate().rev() {
        group = group.child(
            el().size(size, size)
                .pin(Some(i as f32 * shift), Some(0.0), None, None)
                .radius(size / 2.0)
                .fill(c(PANEL))
                .border(1.0, c(BORDER))
                .center()
                .child(character_avatar(s, id, size - 2.0)),
        );
    }
    group
}

fn square_check(checked: bool) -> El {
    el().size(17.0, 17.0)
        .radius(4.0)
        .center()
        .fill(c(if checked { ACCENT } else { SETTINGS_FIELD }))
        .border(1.0, c(if checked { ACCENT_HOVER } else { MUTED }))
        .children(checked.then(|| sk::glyph('\u{f00c}', 10.0, TEXT)))
}

pub(super) fn character_choice(s: &State, layer: &mut Vec<El>) -> El {
    let personal = s.personal.active && !s.personal.viewing_hardcore();
    let prefix = if personal { "personal" } else { "sandbox" };
    let trigger_key = format!("{prefix}-character-trigger");
    let (roster, enabled, open, editing, can_group) = if personal {
        let menu = &s.personal.roster_menu;
        (
            s.personal.current().map(|(roster, _)| roster),
            s.personal_connected(),
            menu.open(),
            menu.draft(),
            true,
        )
    } else {
        let (open, editing) = s.roster_read();
        let roster = if s.game_history_read_only() {
            s.selection.map(|v| ChatRoster::single(v.character))
        } else {
            s.chat_roster()
                .or_else(|| s.selection.map(|v| ChatRoster::single(v.character)))
        };
        (
            roster,
            s.roster_editable(),
            open,
            editing,
            s.group_roster_editable(),
        )
    };
    let selected = roster.and_then(|r| r.members().next());
    let editing = editing.filter(|_| can_group);
    let all_history = !personal && s.all_mitas_history();
    let binding = s.roster_binding();
    let personal_binding = s.personal.roster_menu.publication();
    let epoch = s.navigation_epoch();
    let dispatch = move |s: &mut State, intent| {
        if personal {
            s.personal_roster_intent(epoch, personal_binding, intent);
        } else {
            s.roster_intent(binding, intent);
        }
    };
    let caption = if all_history {
        s.t(i18n("rune.inspector.all", "Все Миты"))
    } else {
        roster_caption(s, roster)
    };
    let trigger = rune_kit::headless::Button::new(
        row()
            .key(trigger_key.clone())
            .w_full()
            .min_w(0.0)
            .h(32.0)
            .radius(8.0)
            .px(8.0)
            .gap(6.0)
            .items_center()
            .fill(c(SETTINGS_FIELD))
            .border(1.0, c(SETTINGS_FIELD_BORDER))
            .hover_fill(c(SETTINGS_BUTTON_HOVER))
            .child(if all_history {
                sk::glyph('\u{f500}', 18.0, MUTED)
            } else {
                member_avatars(s, roster, 22.0)
            })
            .child(
                label(&caption, 12.0, 550.0, TEXT)
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate(),
            )
            .child(sk::glyph('\u{f078}', 10.0, MUTED)),
    )
    .label(caption)
    .expanded(open)
    .disabled(!enabled)
    .has_popup(rune::HasPopup::Dialog)
    .on_press(move |s: &mut State| dispatch(s, RosterIntent::Toggle))
    .build();
    if !open {
        return trigger;
    }
    let group = editing.is_some();
    let visual = |id: CharacterId, checked: bool, title: String| {
        row()
            .key(format!("{prefix}-character-{}", id.as_str()))
            .w_full()
            .h(34.0)
            .gap(8.0)
            .items_center()
            .pr(8.0)
            .radius(6.0)
            .focus_ring(2.0, 1.0, c(ACCENT))
            .fill(c(if checked { ACCENT_SOFT } else { TRANSPARENT }))
            .hover_fill(c(SETTINGS_BUTTON_HOVER))
            .child(
                el().key(format!("{prefix}-character-accent-{}", id.as_str()))
                    .size(3.0, 22.0)
                    .radius(1.5)
                    .fill(c(if !group && checked {
                        ACCENT_HOVER
                    } else {
                        TRANSPARENT
                    })),
            )
            .child(character_avatar(s, id, 26.0))
            .child(
                label(
                    title,
                    12.0,
                    if checked { 650.0 } else { 500.0 },
                    if checked { TEXT } else { MUTED },
                )
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
            )
            .children(group.then(|| {
                square_check(checked).key(format!("{prefix}-character-check-{}", id.as_str()))
            }))
    };
    let list = if let Some(members) = editing {
        col()
            .w_full()
            .gap(2.0)
            .children(CharacterId::ALL.into_iter().map(|id| {
                let checked = members.contains(&id);
                let title = s.t(character_definition(id).name);
                rune_kit::headless::Checkbox::new(checked, visual(id, checked, title.clone()))
                    .label(title)
                    .disabled(!enabled || (checked && members.len() == 1))
                    .on_toggle(move |s: &mut State| dispatch(s, RosterIntent::Member(id, checked)))
                    .build()
            }))
    } else {
        use rune_kit::headless::{Listbox, ListboxItem};
        Listbox::new(format!("{prefix}-character-choice"))
            .label(s.t(i18n("rune.session-panel.character", "Персонаж")))
            .container(col().w_full().gap(2.0))
            .items(CharacterId::ALL.into_iter().map(|id| {
                let checked = !all_history && selected == Some(id);
                let title = s.t(character_definition(id).name);
                ListboxItem::new(id.as_str(), title.clone())
                    .selected(checked)
                    .disabled(!enabled)
                    .visual(visual(id, checked, title))
            }))
            .on_choose(move |s: &mut State, _, key| {
                if let Some(id) = CharacterId::parse(key) {
                    dispatch(s, RosterIntent::Select(id));
                }
            })
            .build()
    };
    let group_title = s.t(i18n(
        "rune.session-panel.group-dialogue",
        "Групповой диалог",
    ));
    let toggle = rune_kit::headless::Checkbox::new(
        group,
        row()
            .key(format!("{prefix}-group-toggle"))
            .w_full()
            .h(36.0)
            .gap(8.0)
            .px(8.0)
            .items_center()
            .radius(7.0)
            .hover_fill(c(SETTINGS_BUTTON_HOVER))
            .child(square_check(group))
            .child(
                label(group_title.clone(), 12.0, 600.0, TEXT)
                    .grow(1.0)
                    .truncate(),
            ),
    )
    .label(group_title)
    .disabled(!enabled)
    .on_toggle(move |s: &mut State| dispatch(s, RosterIntent::Group(group)))
    .build();
    layer.push(
        col()
            .key(format!("{prefix}-character-menu"))
            .role("dialog")
            .label(s.t(i18n(
                "rune.session-panel.dialogue-participants",
                "Участники диалога",
            )))
            .w(240.0)
            .max_h(400.0)
            .padding(5.0)
            .gap(4.0)
            .radius(10.0)
            .fill(c(PANEL))
            .border(1.0, c(BORDER))
            .shadow(5.0, 20.0, c("#00000066"))
            .child(
                col()
                    .w_full()
                    .shrink()
                    .min_h(0.0)
                    .scroll(ScrollSpec::default())
                    .child(list),
            )
            .children((!personal).then(divider))
            .children((!personal).then(|| {
                sk::button(
                    "sandbox-all-mitas",
                    s.t(i18n("rune.inspector.all", "Все Миты")),
                    Some('\u{f500}'),
                    all_history,
                    |visual| visual.w_full(),
                )
                .on_press(move |s: &mut State| dispatch(s, RosterIntent::AllHistory))
                .build()
            }))
            .children(can_group.then_some(toggle))
            .focus_return(trigger_key.clone())
            .modal(true, move |s: &mut State| dispatch(s, RosterIntent::Finish))
            .anchored_fit(trigger_key, Side::Bottom, Align::Center, 5.0),
    );
    trigger
}

fn prompt_name(s: &State) -> String {
    s.inspector_character()
        .and_then(|character| {
            s.api_ui
                .catalog
                .as_ref()
                .and_then(|catalog| catalog.assignments.prompt_sets.get(&character).cloned())
        })
        .unwrap_or_else(|| {
            if s.inspector_character().is_some() && s.settings.is_some() {
                s.t(i18n("rune.session-panel.default-selection", "По умолчанию"))
            } else {
                "—".into()
            }
        })
}

pub(super) fn model_name(s: &State) -> String {
    snapshot_model_name(s, s.inspector_snapshot())
}

pub(super) fn snapshot_model_name(
    s: &State,
    snapshot: Option<&neuromita::presentation::ConversationSnapshot>,
) -> String {
    if snapshot.is_some_and(|snapshot| snapshot.group.is_some() && !snapshot.read_only) {
        return s.t(i18n(
            "rune.session-panel.per-character-settings",
            "По настройкам персонажей",
        ));
    }
    snapshot
        .map(|snapshot| match &snapshot.model {
            Ok(model) => match &snapshot.preset_name {
                Some(name) => format!("{name} · {model}"),
                None => model.clone(),
            },
            Err(_) => s.t(i18n("rune.session-panel.not-configured", "Не настроена")),
        })
        .unwrap_or_else(|| "—".into())
}

#[derive(Clone, Copy)]
enum Tone {
    Neutral,
    Ready,
}

impl Tone {
    fn style(self) -> (&'static str, &'static str) {
        match self {
            Self::Neutral => ("neutral", SUBTLE),
            Self::Ready => ("ready", ACCENT_HOVER),
        }
    }
}

fn trailing(toggle: Option<El>, settings: Option<El>) -> El {
    row()
        .w(78.0)
        .shrink()
        .gap(8.0)
        .items_center()
        .child(el().w(42.0).h(22.0).children(toggle))
        .child(el().w(28.0).h(28.0).children(settings))
}

fn status_row(
    key: &str,
    title: String,
    detail: String,
    tone: Tone,
    toggle: Option<El>,
    settings: Option<El>,
) -> El {
    let (state, color) = tone.style();
    row()
        .key(key)
        .w_full()
        .min_h(35.0)
        .gap(8.0)
        .items_center()
        .child(
            el().key(format!("{key}-{state}"))
                .size(8.0, 8.0)
                .radius(4.0)
                .fill(c(color))
                .a11y_hidden(),
        )
        .child(
            col()
                .key(format!("{key}-copy"))
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(label(title, 12.0, 650.0, TEXT).wrap())
                .child(
                    label(&detail, 11.0, 400.0, MUTED)
                        .truncate()
                        .help_when_truncated(detail),
                ),
        )
        .child(trailing(toggle, settings))
}

#[derive(Clone, Copy)]
enum Readiness {
    Ready,
    Action,
    Error,
    Off,
    Unknown,
}

fn capability_row(
    key: &str,
    icon: char,
    title: String,
    (detail, readiness): (String, Readiness),
    switch: El,
) -> El {
    let (state, surface, foreground) = match readiness {
        Readiness::Ready => ("ready", "#263417", "#B6E66F"),
        Readiness::Action => ("action", "#433216", "#F2CA73"),
        Readiness::Error => ("error", "#4B1E2A", "#FFD2D9"),
        Readiness::Off => ("off", "#292735", "#938C9E"),
        Readiness::Unknown => ("unknown", "#292735", "#938C9E"),
    };
    row()
        .key(key)
        .w_full()
        .min_h(35.0)
        .gap(8.0)
        .items_center()
        .child(
            el().key(format!("{key}-{state}"))
                .size(32.0, 32.0)
                .radius(7.0)
                .fill(c(surface))
                .center()
                .a11y_hidden()
                .child(sk::glyph(icon, 14.0, foreground)),
        )
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(label(title, 12.0, 650.0, TEXT).truncate())
                .child(
                    label(&detail, 11.0, 450.0, MUTED)
                        .truncate()
                        .help_when_truncated(detail.clone()),
                ),
        )
        .child(switch.description(detail))
}

fn status(s: &State) -> El {
    use Readiness::{Action, Error, Off, Ready, Unknown};
    let read = s.session_read();
    let values = read.values;
    let controls = read.controls;
    let standard = read.standard;
    let off = || (s.t(i18n("rune.session-panel.off", "Выключено")), Off);
    let unknown = || {
        (
            s.t(i18n("rune.session-panel.no-status", "Нет данных")),
            Unknown,
        )
    };
    let voice_on = values.is_some_and(|v| v.voice.in_launcher);
    let mic_on = values.is_some_and(|v| v.speech.asr.enabled);
    let game_on = values.is_some_and(|v| v.game_link.enabled);
    let rag_on = values.is_some_and(|v| v.history_generation.mode != HistoryGenerationMode::Off);
    let screen_on = values.is_some_and(|v| v.capture.screen_allowed);
    let webcam_on = values.is_some_and(|v| v.capture.webcam_allowed);
    let game = if values.is_none() {
        unknown()
    } else if !game_on {
        off()
    } else {
        match read.game_links {
            Some(0) => (
                s.t(i18n(
                    "rune.session-panel.connect-the-game",
                    "Подключите игру",
                )),
                Action,
            ),
            Some(_) => (
                s.t(i18n("rune.session-panel.connected", "Подключено")),
                Ready,
            ),
            None => (
                s.t(i18n(
                    "rune.session-panel.connection-unavailable",
                    "Связь недоступна",
                )),
                Error,
            ),
        }
    };
    let voice = match values.map(|v| &v.speech.tts) {
        None => unknown(),
        Some(_) if !voice_on => off(),
        Some(p) if !p.enabled => (
            s.t(i18n(
                "rune.session-panel.enable-tts-in-settings",
                "Включите озвучку в настройках",
            )),
            Action,
        ),
        Some(p) => match p.backend {
            TtsBackend::Local if values.is_none_or(|v| v.speech.tts_model.is_none()) => (
                s.t(i18n("rune.session-panel.choose-a-model", "Выберите модель")),
                Action,
            ),
            TtsBackend::Local => match read.voice_phase {
                RuntimePhase::ModelReady => {
                    (s.t(i18n("rune.session-panel.ready", "Готово")), Ready)
                }
                RuntimePhase::Failed => (
                    s.t(i18n("rune.session-panel.voice-error", "Ошибка озвучки")),
                    Error,
                ),
                RuntimePhase::Starting | RuntimePhase::WorkerRunning => (
                    s.t(i18n(
                        "rune.session-panel.loading-model",
                        "Модель загружается…",
                    )),
                    Action,
                ),
                RuntimePhase::Stopped => (
                    s.t(i18n(
                        "rune.session-panel.model-is-not-running",
                        "Модель не запущена",
                    )),
                    Action,
                ),
            },
            TtsBackend::Telegram if !read.telegram_ready => (
                s.t(i18n(
                    "rune.session-panel.connect-telegram",
                    "Подключите Telegram",
                )),
                Action,
            ),
            TtsBackend::Api => match read.api_voice {
                None => unknown(),
                Some(RemoteVoiceReadiness::MissingPreset) => (
                    s.t(i18n(
                        "rune.session-panel.choose-a-preset",
                        "Выберите пресет",
                    )),
                    Action,
                ),
                Some(RemoteVoiceReadiness::MissingKey) => (
                    s.t(i18n(
                        "rune.session-panel.enter-an-api-key",
                        "Укажите ключ API",
                    )),
                    Action,
                ),
                Some(RemoteVoiceReadiness::MissingVoice) => (
                    s.t(i18n("rune.session-panel.choose-a-voice", "Выберите голос")),
                    Action,
                ),
                Some(RemoteVoiceReadiness::Configured) => (
                    s.t(i18n("rune.session-panel.configured", "Настроено")),
                    Ready,
                ),
            },
            TtsBackend::Telegram => (
                s.t(i18n("rune.session-panel.configured", "Настроено")),
                Ready,
            ),
        },
    };
    let mic = if values.is_none() {
        unknown()
    } else if !mic_on {
        off()
    } else {
        match read.speech_phase {
            SpeechSessionPhase::Listening => {
                (s.t(i18n("rune.session-panel.listening", "Слушает")), Ready)
            }
            SpeechSessionPhase::Starting | SpeechSessionPhase::Stopping => (
                s.t(i18n("rune.session-panel.please-wait", "Подождите…")),
                Action,
            ),
            SpeechSessionPhase::Failed => (
                s.t(i18n(
                    "rune.session-panel.microphone-error",
                    "Ошибка микрофона",
                )),
                Error,
            ),
            SpeechSessionPhase::Stopped => (
                s.t(i18n(
                    "rune.session-panel.start-voice-input",
                    "Начните запись",
                )),
                Action,
            ),
        }
    };
    let restore = read.rag_restore;
    let rag = match values {
        None => unknown(),
        Some(_) if !rag_on => off(),
        Some(v)
            if matches!(
                v.history_generation.mode,
                HistoryGenerationMode::Vector
                    | HistoryGenerationMode::Fusion
                    | HistoryGenerationMode::VectorFts
                    | HistoryGenerationMode::VectorKeywordFts
            ) && v.native_knowledge.0.is_none() =>
        {
            (
                s.t(i18n(
                    "rune.session-panel.set-up-retrieval-models",
                    "Настройте модели поиска",
                )),
                Action,
            )
        }
        Some(_) => (s.t(i18n("rune.session-panel.ready", "Готово")), Ready),
    };
    let capture_available = read.capture_available;
    let screen = if values.is_none() {
        unknown()
    } else if !screen_on {
        off()
    } else if !capture_available {
        (
            s.t(i18n(
                "rune.session-panel.capture-unavailable",
                "Захват недоступен",
            )),
            Error,
        )
    } else {
        (
            s.t(i18n(
                "rune.session-panel.ready-for-manual-capture",
                "Готово вручную",
            )),
            Ready,
        )
    };
    let webcam = if values.is_none() {
        unknown()
    } else if !webcam_on {
        off()
    } else if !capture_available {
        (
            s.t(i18n(
                "rune.session-panel.capture-unavailable",
                "Захват недоступен",
            )),
            Error,
        )
    } else if values.is_some_and(|v| v.capture.camera.device_id.is_some()) {
        if read.selected_camera_missing {
            (
                s.t(i18n(
                    "rune.session-panel.choose-an-available-webcam",
                    "Выберите доступную камеру",
                )),
                Action,
            )
        } else {
            (
                s.t(i18n("rune.session-panel.webcam-selected", "Камера выбрана")),
                Ready,
            )
        }
    } else {
        (
            s.t(i18n(
                "rune.session-panel.choose-a-webcam",
                "Выберите камеру",
            )),
            Action,
        )
    };
    let binding = s.inspector_binding();
    let control = |key: &str, title: String, checked: bool, enabled: bool, edit: ControlEdit| {
        sk::switch_control(key, title, checked, enabled, move |s| {
            s.sandbox_capability_at(binding, edit)
        })
    };
    let no_write = |key: &str, title: String, checked: bool| {
        sk::switch_control(key, title, checked, false, |_| {})
    };
    let game_switch = control(
        "sandbox-game-toggle",
        s.t(i18n(
            "rune.session-panel.allow-game-connection",
            "Разрешить связь с игрой",
        )),
        game_on,
        standard,
        ControlEdit::GameLink { observed: game_on },
    );
    let rag_switch = match values {
        Some(v) => {
            let expected = v.history_generation;
            let mode = if rag_on {
                HistoryGenerationMode::Off
            } else {
                restore
            };
            let available = standard
                && crate::desktop::features::knowledge::KnowledgeFeature::mode_available(
                    mode,
                    expected.mode,
                    v.native_knowledge.0.is_some(),
                );
            sk::switch_control(
                "sandbox-rag-toggle",
                s.t(i18n("rune.session-panel.rag", "RAG")),
                rag_on,
                available,
                move |s| s.sandbox_knowledge_mode_at(binding, expected.mode, mode),
            )
        }
        None => no_write("sandbox-rag-toggle", "RAG".into(), false),
    };
    let capture_switch = |key: &str, title: String, on: bool, webcam: bool| {
        control(
            key,
            title,
            on,
            standard,
            if webcam {
                ControlEdit::Webcam { observed: on }
            } else {
                ControlEdit::Screen { observed: on }
            },
        )
    };
    col()
        .key("sandbox-capability-panel")
        .w_full()
        .gap(4.0)
        .child(capability_row(
            "sandbox-status-game",
            '\u{f11b}',
            s.t(i18n(
                "rune.session-panel.game-connection",
                "Подключение к игре",
            )),
            game,
            game_switch,
        ))
        .child(capability_row(
            "sandbox-status-voice",
            '\u{f028}',
            s.t(i18n("rune.session-panel.voice", "Озвучка")),
            voice,
            control(
                "sandbox-voice-toggle",
                s.t(i18n(
                    "rune.session-panel.voice-in-launcher",
                    "Озвучка в лаунчере",
                )),
                voice_on,
                controls,
                ControlEdit::ChatVoice { observed: voice_on },
            ),
        ))
        .child(capability_row(
            "sandbox-status-mic",
            '\u{f130}',
            s.t(i18n("rune.session-panel.microphone", "Микрофон")),
            mic,
            control(
                "sandbox-mic-toggle",
                s.t(i18n(
                    "rune.session-panel.speech-recognition",
                    "Распознавание речи",
                )),
                mic_on,
                controls,
                ControlEdit::Asr { observed: mic_on },
            ),
        ))
        .child(capability_row(
            "sandbox-status-rag",
            '\u{f02d}',
            "RAG".into(),
            rag,
            rag_switch,
        ))
        .child(capability_row(
            "sandbox-status-screen",
            '\u{f390}',
            s.t(i18n("rune.session-panel.screen", "Экран")),
            screen,
            capture_switch(
                "sandbox-screen-toggle",
                s.t(i18n(
                    "rune.session-panel.allow-screen-capture",
                    "Разрешить захват экрана",
                )),
                screen_on,
                false,
            ),
        ))
        .child(capability_row(
            "sandbox-status-webcam",
            '\u{f03d}',
            s.t(i18n("rune.session-panel.webcam", "Веб-камера")),
            webcam,
            capture_switch(
                "sandbox-webcam-toggle",
                s.t(i18n(
                    "rune.session-panel.allow-webcam-capture",
                    "Разрешить веб-камеру",
                )),
                webcam_on,
                true,
            ),
        ))
}

fn session(s: &State, _layer: &mut Vec<El>) -> El {
    let has_selection = s.inspector_character().is_some();
    let gear = icon_button(
        "sandbox-open-character-settings",
        s.t(i18n(
            "rune.session-panel.character-settings",
            "Настройки персонажа",
        )),
        '',
        28.0,
        has_selection,
        false,
    );
    let binding = s.inspector_binding();
    let gear = gear
        .on_press(move |s: &mut State| {
            s.inspector_intent(binding, InspectorIntent::CharacterSettings)
        })
        .build();
    let model_tone = if s
        .inspector_snapshot()
        .is_some_and(|snapshot| snapshot.group.is_some() || snapshot.model.is_ok())
    {
        Tone::Ready
    } else {
        Tone::Neutral
    };
    col()
        .w_full()
        .gap(9.0)
        .child(super::personal::switcher(s))
        .child(strip(
            s.t(i18n("rune.session-panel.session", "Сессия")),
            '',
            "sandbox-session-active",
            col()
                .w_full()
                .gap(4.0)
                .child(status_row(
                    "sandbox-session-model",
                    s.t(i18n("rune.session-panel.model", "Модель")),
                    model_name(s),
                    model_tone,
                    None,
                    None,
                ))
                .child(status_row(
                    "sandbox-session-prompt",
                    s.t(i18n("rune.session-panel.prompt", "Промпт")),
                    prompt_name(s),
                    if has_selection && s.settings.is_some() {
                        Tone::Ready
                    } else {
                        Tone::Neutral
                    },
                    None,
                    Some(gear),
                )),
        ))
        .child(divider())
        .child(strip(
            s.t(i18n("rune.session-panel.capabilities", "Возможности")),
            '',
            "sandbox-session-status",
            status(s),
        ))
}

fn action_group(key: &str, actions: Vec<El>) -> Option<El> {
    (!actions.is_empty()).then(|| {
        col()
            .key(key)
            .w_full()
            .gap(6.0)
            .child(divider().key(format!("{key}-divider")))
            .children(actions)
    })
}

fn diagnostics_available(s: &State) -> bool {
    if s.personal.active {
        s.personal_connected() && s.origin().is_some() && s.personal_diagnostic_request().is_some()
    } else {
        s.sandbox_connected()
    }
}

fn actions(s: &State) -> El {
    let live = s.sandbox_live();
    let can_change = live
        && !s.group_busy()
        && s.chat().conversation().snapshot().is_some()
        && s.media_idle()
        && s.staged_file().is_none();
    let mut actions = col().w_full().gap(6.0);
    if !s.personal.active {
        actions = actions.child(action(
            s,
            "sandbox-history",
            s.t(i18n("rune.inspector.history", "История диалога")),
            Some('\u{f1c0}'),
            s.sandbox_connected() && !s.group_mode(),
            InspectorIntent::History,
        ));
    }
    let actions = actions
        .child(action(
            s,
            "sandbox-refresh",
            s.t(i18n("rune.inspector.refresh", "Обновить диалог")),
            Some('\u{f021}'),
            if s.personal.active {
                s.personal_connected()
                    && s.personal
                        .current()
                        .is_some_and(|(_, thread)| !thread.busy())
            } else {
                s.sandbox_connected()
            },
            InspectorIntent::Refresh,
        ))
        .child(action(
            s,
            "sandbox-last-request",
            s.t(i18n("rune.inspector.last-request", "Последний запрос")),
            Some('\u{f188}'),
            diagnostics_available(s),
            InspectorIntent::Diagnostics,
        ));
    if s.personal.active {
        return actions;
    }
    actions
        .child(action(
            s,
            "sandbox-header-guide",
            s.t(super::super::super::strings::ref_sandbox_header_guide()),
            Some('\u{f05a}'),
            live && !s.guide_pending(),
            InspectorIntent::Guide,
        ))
        .child(divider())
        .child(action(
            s,
            "sandbox-clear",
            s.t(i18n(
                "rune.inspector.clear-screen",
                "Скрыть с экрана без изменения истории",
            )),
            Some('\u{f1f8}'),
            s.chat()
                .conversation()
                .snapshot()
                .is_some_and(|snapshot| !snapshot.messages.is_empty()),
            InspectorIntent::ClearDisplay,
        ))
        .child(action(
            s,
            "sandbox-reset-character",
            s.t(i18n(
                "rune.session-panel.reset-context",
                "Сбросить контекст",
            )),
            Some('\u{f0e2}'),
            can_change && !s.group_mode(),
            InspectorIntent::Change(ChangeKind::Reset),
        ))
}

fn character_state(s: &State) -> El {
    let mut state = col().w_full().gap(9.0);
    if let Some(snapshot) = s.inspector_snapshot() {
        for (title, value) in [
            (
                s.t(i18n("rune.session-panel.attitude", "Отношение")),
                snapshot.state.attitude,
            ),
            (
                s.t(i18n("rune.session-panel.boredom", "Скука")),
                snapshot.state.boredom,
            ),
            (
                s.t(i18n("rune.session-panel.stress", "Стресс")),
                snapshot.state.stress,
            ),
        ] {
            state = state
                .child(
                    row()
                        .w_full()
                        .items_center()
                        .child(label(title, 12.0, 600.0, TEXT))
                        .child(spacer())
                        .child(label(format!("{value:.1}"), 12.0, 600.0, MUTED)),
                )
                .child(
                    el().w_full().h(6.0).radius(3.0).fill(c(CONTROL)).child(
                        el().h(6.0)
                            .w_frac((value.clamp(0.0, 100.0) / 100.0) as f32)
                            .radius(3.0)
                            .fill(c(ACCENT)),
                    ),
                );
        }
        state = state.child(field(
            s.t(i18n(
                "rune.session-panel.accepted-replies",
                "Ответов принято",
            )),
            snapshot.state.accepted_replies.to_string(),
        ));
    } else {
        state = state.child(sk::hint(s.t(super::super::super::strings::chat_wait())));
    }
    let messages = s
        .inspector_snapshot()
        .map(|v| v.messages.len().to_string())
        .unwrap_or_else(|| "—".into());
    let last = s
        .inspector_snapshot()
        .and_then(|v| v.messages.last())
        .map(|m| m.sequence.to_string())
        .unwrap_or_else(|| "—".into());
    col()
        .w_full()
        .gap(16.0)
        .child(strip(
            s.t(i18n(
                "rune.session-panel.character-state",
                "Состояние персонажа",
            )),
            '\u{f21e}',
            "sandbox-character-state",
            state,
        ))
        .child(strip(
            s.t(i18n(
                "rune.session-panel.context-memory",
                "Контекст и память",
            )),
            '\u{f5dc}',
            "sandbox-context-memory",
            col()
                .w_full()
                .gap(6.0)
                .child(field(
                    s.t(i18n(
                        "rune.session-panel.messages-in-window",
                        "Сообщений в окне",
                    )),
                    messages,
                ))
                .child(field(
                    s.t(i18n(
                        "rune.session-panel.last-event-sequence",
                        "Последнее событие",
                    )),
                    last,
                )),
        ))
        .children(action_group(
            "sandbox-state-actions",
            vec![action(
                s,
                "sandbox-open-memory",
                s.t(i18n(
                    "rune.session-panel.open-rag-memory",
                    "Открыть RAG / память",
                )),
                Some(''),
                true,
                InspectorIntent::OpenMemory,
            )],
        ))
}

fn debug(s: &State) -> El {
    let character = s
        .inspector_character()
        .map(|id| s.t(character_definition(id).name))
        .unwrap_or_else(|| "—".into());
    let selection = s
        .selection
        .filter(|_| !s.personal.active)
        .map(|v| v.revision.to_string())
        .unwrap_or_else(|| "—".into());
    let anchor = s
        .inspector_snapshot()
        .map(|v| v.at.through.to_string())
        .unwrap_or_else(|| "—".into());
    let revision = s
        .settings
        .as_ref()
        .map(|v| v.revision.to_string())
        .unwrap_or_else(|| "—".into());
    let snapshot = s.inspector_snapshot();
    let access = match snapshot {
        None => "—".into(),
        Some(v) if v.read_only => s.t(i18n(
            "rune.inspector.game-readonly",
            "Игровая история · только чтение",
        )),
        Some(_) if !s.personal.active && s.all_mitas_history() => s.t(i18n(
            "rune.inspector.all-readonly",
            "Все Миты · только просмотр",
        )),
        Some(_) => s.t(i18n("rune.inspector.sandbox", "Песочница")),
    };
    let diagnostics = [
        action(
            s,
            "sandbox-debug-request",
            s.t(i18n(
                "rune.session-panel.view-last-request",
                "Посмотреть последний запрос",
            )),
            Some(''),
            diagnostics_available(s),
            InspectorIntent::Diagnostics,
        ),
        action(
            s,
            "sandbox-debug-api",
            s.t(i18n(
                "rune.session-panel.open-api-settings",
                "Открыть API-настройки",
            )),
            Some(''),
            true,
            InspectorIntent::OpenApi,
        ),
    ];
    let display = s.settings.as_ref().map(|v| {
        use super::super::settings::{chat_visibility, structured_display};
        strip(
            s.t(i18n("rune.inspector.display", "Отображение сообщений")),
            '\u{f06e}',
            "sandbox-debug-display",
            col()
                .w_full()
                .gap(6.0)
                .child(chat_visibility(
                    s,
                    &v.values,
                    "sandbox-debug-timestamps",
                    true,
                ))
                .child(chat_visibility(s, &v.values, "sandbox-debug-system", false))
                .child(structured_display(s, &v.values, "sandbox-debug-structured")),
        )
    });
    col()
        .w_full()
        .gap(16.0)
        .child(strip(
            s.t(i18n(
                "rune.session-panel.session-context",
                "Контекст сессии",
            )),
            '\u{f0ae}',
            "sandbox-debug-session",
            col()
                .w_full()
                .gap(6.0)
                .child(field(
                    s.t(i18n("rune.session-panel.character", "Персонаж")),
                    character,
                ))
                .child(field(
                    s.t(i18n("rune.session-panel.prompts", "Промпты")),
                    prompt_name(s),
                ))
                .child(field(
                    s.t(i18n("rune.session-panel.model", "Модель")),
                    model_name(s),
                ))
                .child(field(
                    s.t(i18n("rune.session-panel.history", "История")),
                    access,
                ))
                .children(snapshot.map(|v| {
                    field(
                        s.t(i18n("rune.session-panel.branch", "Ветка")),
                        v.at.branch_id.to_string(),
                    )
                }))
                .child(field(
                    s.t(i18n(
                        "rune.session-panel.selection-revision",
                        "Ревизия выбора",
                    )),
                    selection,
                ))
                .child(field(
                    s.t(i18n(
                        "rune.session-panel.timeline-position",
                        "Позиция Timeline",
                    )),
                    anchor,
                ))
                .child(field(
                    s.t(i18n(
                        "rune.session-panel.settings-revision",
                        "Ревизия настроек",
                    )),
                    revision,
                )),
        ))
        .children(display)
        .children(action_group(
            "sandbox-debug-actions",
            vec![strip(
                s.t(i18n("rune.session-panel.diagnostics", "Диагностика")),
                '',
                "sandbox-debug-diagnostics",
                col().w_full().gap(6.0).children(diagnostics),
            )],
        ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sandbox_inspector_empty_action_group_does_not_render_separator() {
        assert!(action_group("empty", Vec::new()).is_none());
        assert!(action_group("with-action", vec![el()]).is_some());
    }
}
