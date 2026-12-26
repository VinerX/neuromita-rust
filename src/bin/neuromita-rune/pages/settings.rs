use super::super::{
    components::{error_message, scoped_combobox},
    features::{local_voice::Toggle as VoiceToggle, standard_controls::ControlEdit},
    settings_kit as sk,
    settings_state::Tab,
    standard_state::StandardSurface,
    state::{Page, SettingsNavigation, State},
    strings as tr,
    theme::*,
};
use super::standard::ControlToggle;
use neuromita::localization::i18n;
use neuromita::{
    ai_runtime::AiService,
    settings::{AppSettings, PersistenceState, SettingsArea, TtsBackend},
};
use rune::{El, ScrollSpec, col, el, row};
use rune_kit::{ComboboxOption, Slider};

fn tab_icon(tab: Tab) -> char {
    match tab {
        Tab::General => '\u{f013}',
        Tab::Mcp => '\u{f1e6}',
        Tab::Section(area) => match area {
            SettingsArea::Language => '\u{f0ac}',
            SettingsArea::Api => '\u{f1e6}',
            SettingsArea::Characters => '\u{f007}',
            SettingsArea::Voice => '\u{f028}',
            SettingsArea::Asr => '\u{f130}',
            SettingsArea::AiEngine => '\u{f2db}',
            SettingsArea::Games => '\u{f11b}',
            SettingsArea::Models => '\u{f544}',
            SettingsArea::Images => '\u{f03e}',
            SettingsArea::Updates => '\u{f2f1}',
            SettingsArea::Datasets => '\u{f1c0}',
        },
    }
}
fn tab_scroll_button(s: &State, nav: &SettingsNavigation, next: bool) -> El {
    let scroll = nav.scroll.clone();
    let (key, glyph, title) = if next {
        ("settings-tabs-next", '\u{f054}', tr::settings_tabs_next())
    } else {
        ("settings-tabs-prev", '\u{f053}', tr::settings_tabs_prev())
    };
    sk::button_enabled(key, String::new(), Some(glyph), false, true, |button| {
        button.label(s.t(title)).size(30.0, 32.0).px(0.0)
    })
    .on_press(move |_: &mut State, tx: &mut rune::Tx| {
        let Some(pos) = scroll.read() else { return };
        let page = pos.viewport[0] * 0.8;
        let x = pos.offset[0] + if next { page } else { -page };
        tx.scroll_to_x("settings-tab-viewport", x.clamp(0.0, pos.max[0]));
        tx.live_only();
    })
    .build()
}

fn tabs(s: &State, nav: &SettingsNavigation) -> El {
    let active = nav.active;
    let lease = nav.lease;
    rune::memo(
        "settings-tab-chrome",
        (
            active.key(),
            nav.visible_mask,
            s.locale.as_str(),
            nav.scroll.identity(),
            lease.epoch(),
        ),
        || {
            let offset = nav.scroll.clone();
            let wheel = offset.clone();
            use rune_kit::headless::{TabActivation, TabItem, Tabs};
            let selected_index = nav.visible_tabs().position(|t| t == active);
            let strip = Tabs::new("settings-navigation")
                .label(s.t(tr::page_settings_title()))
                .activation(TabActivation::Manual)
                .selected_opt(selected_index)
                .tablist(
                    row()
                        .key("settings-tabs")
                        .w_full()
                        .h(42.0)
                        .gap(3.0)
                        .px(10.0)
                        .justify_center(),
                )
                .tabs(nav.visible_tabs().map(|tab| {
                    let title = s.t(tab.title());
                    let selected = active == tab;
                    let item = row()
                        .key(format!("settings-tab-{}", tab.key()))
                        .focus_ring(2.0, 1.0, c(ACCENT))
                        .h(42.0)
                        .px(14.0)
                        .items_center()
                        .gap(6.0)
                        .hover_fill(c(SETTINGS_BUTTON_HOVER))
                        .child(el().w(20.0).center().child(sk::static_glyph(
                            tab_icon(tab),
                            14.0,
                            if selected { TEXT } else { MUTED },
                        )))
                        .child(label(
                            title.clone(),
                            12.0,
                            if selected { 700.0 } else { 600.0 },
                            if selected { TEXT } else { MUTED },
                        ))
                        .child(
                            el().pin(Some(0.0), None, Some(0.0), Some(0.0))
                                .h(2.0)
                                .fill(c(if selected { ACCENT } else { TRANSPARENT })),
                        );
                    let mut native = TabItem::new(tab.key(), title).trigger(item);
                    if selected {
                        native = native.controls("settings-section-content");
                    }
                    native
                }))
                .on_select(move |s: &mut State, _, key| {
                    if let Some(tab) = Tab::all().find(|t| t.key() == key) {
                        s.settings_tab_intent(lease, tab);
                    }
                })
                .build_tablist();
            col()
                .w_full()
                .gap(0.0)
                .child(
                    row()
                        .w_full()
                        .items_center()
                        .gap(4.0)
                        .child(tab_scroll_button(s, nav, false))
                        .child(
                            el().key("settings-tab-viewport")
                                .grow(1.0)
                                .h(42.0)
                                .min_w(0.0)
                                .scroll_x()
                                .on_layout_tx(move |s: &mut State, _, tx| {
                                    if s.admits_mount(lease) {
                                        tx.scroll_into_view(format!(
                                            "settings-tab-{}",
                                            active.key()
                                        ));
                                    }
                                    tx.live_only();
                                })
                                .scroll_edge_fade(22.0)
                                .on_scroll_offset(move |position| offset.set(position))
                                .on_wheel_any(move |event, tx| {
                                    if event.dx != 0.0 || event.dy == 0.0 || event.mods.ctrl {
                                        return false;
                                    }
                                    let Some(position) = wheel.read() else {
                                        return false;
                                    };
                                    if position.max[0] <= 0.0 {
                                        return false;
                                    }
                                    tx.scroll_to_x(
                                        "settings-tab-viewport",
                                        position.offset[0] + event.dy,
                                    );
                                    tx.live_only();
                                    true
                                })
                                .child(strip),
                        )
                        .child(tab_scroll_button(s, nav, true)),
                )
                .child(el().w_full().h(1.0).fill(c(SETTINGS_BUTTON_BORDER)))
        },
    )
}
pub(super) fn structured_display(s: &State, v: &AppSettings, key_prefix: &str) -> El {
    use neuromita::settings::StructuredDisplayMode as Mode;
    let binding = s.chat_visibility_binding();
    let enabled = s.standard_editable() && binding.is_some();
    let observed = v.interface.structured_display;
    let expanded = v.interface.chat_presentation.structured_expanded_by_default;
    let expanded_label = s.t(i18n(
        "rune.display.expanded",
        "Разворачивать детали ответа по умолчанию",
    ));
    col()
        .w_full()
        .gap(6.0)
        .child(sk::ink(
            s.t(i18n("rune.display.structured", "Структурированный вывод")),
        ))
        .child(
            row().w_full().gap(6.0).children(
                [
                    (
                        Mode::Off,
                        "off",
                        s.t(i18n("rune.display.mode-off", "Выключен")),
                    ),
                    (
                        Mode::Brief,
                        "brief",
                        s.t(i18n("rune.display.mode-brief", "Кратко")),
                    ),
                    (
                        Mode::Json,
                        "json",
                        s.t(i18n("rune.display.mode-json", "JSON")),
                    ),
                ]
                .into_iter()
                .map(|(mode, key, title)| {
                    sk::button_enabled(
                        &format!("{prefix}-{key}", prefix = key_prefix),
                        title,
                        None,
                        v.interface.structured_display == mode,
                        enabled,
                        |visual| visual.grow(1.0).min_w(0.0),
                    )
                    .on_press(move |s: &mut State| {
                        s.chat_visibility_at(
                            binding,
                            ControlEdit::Structured {
                                observed,
                                desired: mode,
                            },
                        )
                    })
                    .build()
                }),
            ),
        )
        .child(
            row()
                .w_full()
                .min_h(26.0)
                .items_center()
                .gap(10.0)
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .child(sk::ink(expanded_label.clone()).wrap()),
                )
                .child(sk::switch_control(
                    &format!("{key_prefix}-expanded"),
                    expanded_label,
                    expanded,
                    enabled && observed != Mode::Off,
                    move |s| {
                        s.chat_visibility_at(
                            binding,
                            ControlEdit::StructuredExpanded { observed: expanded },
                        )
                    },
                )),
        )
}

pub(super) fn chat_visibility(s: &State, v: &AppSettings, key: &str, timestamps: bool) -> El {
    let presentation = v.interface.chat_presentation;
    let (title, on, action) = if timestamps {
        let observed = presentation.show_timestamps;
        (
            s.t(i18n(
                "rune.display-options.show-timestamps",
                "Показывать метки времени",
            )),
            observed,
            ControlEdit::ChatTimestamps { observed },
        )
    } else {
        let observed = presentation.show_system_messages;
        (
            s.t(i18n(
                "rune.display-options.show-system-messages",
                "Показывать системные сообщения",
            )),
            observed,
            ControlEdit::ChatSystem { observed },
        )
    };
    let binding = s.chat_visibility_binding();
    row()
        .w_full()
        .min_h(26.0)
        .items_center()
        .gap(10.0)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(sk::ink(title.clone()).wrap()),
        )
        .child(sk::switch_control(
            key,
            title,
            on,
            s.standard_editable() && binding.is_some(),
            move |s| s.chat_visibility_at(binding, action),
        ))
}

fn local_control(s: &State) -> El {
    let Some(status) = &s.local_control else {
        return sk::hint(s.t(tr::settings_ipc_offline()));
    };
    let enabled = status.enabled;
    let title = s.t(tr::settings_ipc_enabled());
    let mut panel = col().gap(6.0).child(
        row()
            .items_center()
            .gap(10.0)
            .child(sk::ink(title.clone()).grow(1.0))
            .child(sk::switch_control(
                "settings-local-control-enabled",
                title,
                enabled,
                !s.preview && !s.settings_locked(),
                move |s| {
                    s.dispatch(
                        crate::desktop_common::contracts::Command::SetLocalControlEnabled(!enabled),
                    );
                },
            )),
    );
    if let Some(address) = status.bound_address.filter(|_| status.running) {
        panel = panel
            .child(sk::ink(format!("LocalControl · {address}")))
            .child(sk::hint(format!(
                "neuromita agent --addr {address} inspect features"
            )));
    } else {
        panel = panel.child(sk::hint(s.t(if enabled {
            tr::settings_ipc_unavailable()
        } else {
            tr::settings_ipc_disabled()
        })));
    }
    if let Some(error) = &status.last_error {
        panel = panel.child(sk::hint(error.to_string()));
    }
    panel
}

fn archive_retention(s: &State, v: &AppSettings) -> El {
    use neuromita::settings::ArchiveRetention as Term;
    let stamp = s.standard_stamp(StandardSurface::Privacy);
    let observed = v.request_archive;
    col()
        .w_full()
        .gap(6.0)
        .child(sk::ink(s.t(tr::archive_retention_title())).wrap())
        .child(
            row()
                .w_full()
                .gap(6.0)
                .children(Term::ALL.into_iter().map(|selected| {
                    let (key, title) = match selected {
                        Term::Manual => ("manual", tr::archive_retention_manual()),
                        Term::Day => ("day", tr::archive_retention_day()),
                        Term::Week => ("week", tr::archive_retention_week()),
                        Term::Month => ("month", tr::archive_retention_month()),
                    };
                    sk::button_enabled(
                        &format!("archive-retention-{key}"),
                        s.t(title),
                        None,
                        observed.retention == selected,
                        s.standard_editable(),
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State| {
                        s.standard_control_at(
                            stamp,
                            ControlEdit::ArchiveRetention { observed, selected },
                        )
                    })
                    .build()
                })),
        )
        .child(sk::hint(s.t(tr::archive_retention_note())))
}

fn general(s: &State, v: &AppSettings) -> El {
    let mut visibility = col().w_full().gap(6.0);
    for tab in Tab::all() {
        let Tab::Section(area) = tab else { continue };
        if area == SettingsArea::Language {
            continue;
        }
        let on = tab.visible(Some(v));
        visibility = visibility.child(super::standard::control_toggle(
            s,
            ControlToggle {
                key: &format!("settings-visible-{}", tab.key()),
                title: s.t(tab.title()),
                description: None,
                on,
                enabled: true,
                surface: StandardSurface::Visibility,
                edit: ControlEdit::Visibility { area, observed: on },
            },
        ));
    }
    let saved = match s.settings.as_ref().map(|v| &v.persistence) {
        Some(PersistenceState::Saved(_)) => s.t(tr::ref_settings_saved()),
        Some(PersistenceState::Failed { .. }) => s.t(tr::ref_settings_save_failed()),
        _ => s.t(tr::ref_settings_saving()),
    };
    let core = match &s.connection {
        super::super::state::Connection::Connected(_) => tr::ref_settings_core_ready(),
        super::super::state::Connection::Connecting => tr::ref_settings_core_starting(),
        _ => tr::ref_settings_core_unavailable(),
    };
    col()
        .w_full()
        .gap(12.0)
        .child(sk::collapsible(
            s,
            "visibility",
            s.t(tr::ref_settings_general_visible_sections()),
            Some(s.t(tr::ref_settings_general_visible_sections_note())),
            '\u{f1de}',
            true,
            visibility,
        ))
        .child(sk::collapsible(
            s,
            "sandbox-panels",
            s.t(tr::ref_settings_general_sandbox_panels()),
            Some(s.t(tr::ref_settings_general_sandbox_panels_note())),
            '\u{f0c3}',
            false,
            sk::hint(s.t(tr::ref_settings_general_panel_controls_pending())),
        ))
        .child(sk::collapsible(
            s,
            "privacy",
            s.t(tr::ref_settings_general_privacy()),
            None,
            '\u{f505}',
            false,
            col()
                .gap(12.0)
                .child(super::standard::control_toggle(
                    s,
                    ControlToggle {
                        key: "settings-hide-private",
                        title: s.t(tr::ref_settings_general_hide_private()),
                        description: Some(s.t(tr::ref_settings_general_hide_private_note())),
                        on: v.interface.hide_private,
                        enabled: true,
                        surface: StandardSurface::Privacy,
                        edit: ControlEdit::HidePrivate {
                            observed: v.interface.hide_private,
                        },
                    },
                ))
                .child(super::standard::control_toggle(
                    s,
                    ControlToggle {
                        key: "settings-request-archive",
                        title: s.t(tr::request_archive_title()),
                        description: Some(s.t(tr::request_archive_note())),
                        on: v.request_archive.enabled,
                        enabled: true,
                        surface: StandardSurface::Privacy,
                        edit: ControlEdit::RequestArchive {
                            observed: v.request_archive.enabled,
                        },
                    },
                ))
                .child(archive_retention(s, v)),
        ))
        .child(super::super::state::profile::panel(s))
        .child(sk::collapsible(
            s,
            "ipc",
            s.t(tr::ref_settings_general_ipc()),
            Some(s.t(tr::ref_settings_general_ipc_note())),
            '\u{e55d}',
            false,
            local_control(s),
        ))
        .child(sk::collapsible(
            s,
            "chat",
            s.t(tr::ref_settings_general_chat()),
            None,
            '\u{f086}',
            false,
            col()
                .gap(10.0)
                .child(super::standard::control_toggle(
                    s,
                    ControlToggle {
                        key: "settings-general-launcher-voice",
                        title: s.t(tr::ref_settings_voice_launcher()),
                        description: None,
                        on: v.voice.in_launcher,
                        enabled: true,
                        surface: StandardSurface::Chat,
                        edit: ControlEdit::ChatVoice {
                            observed: v.voice.in_launcher,
                        },
                    },
                ))
                .child(super::standard::control_toggle(
                    s,
                    ControlToggle {
                        key: "settings-general-game-voice",
                        title: s.t(tr::ref_settings_voice_game()),
                        description: None,
                        on: v.voice.in_game,
                        enabled: true,
                        surface: StandardSurface::Chat,
                        edit: ControlEdit::GameVoice {
                            observed: v.voice.in_game,
                        },
                    },
                ))
                .child(super::standard::number(
                    s,
                    super::super::standard_state::Number::ChatFont,
                    s.t(i18n(
                        "rune.display-options.chat-font-size",
                        "Размер шрифта чата",
                    )),
                ))
                .child(super::standard::number(
                    s,
                    super::super::standard_state::Number::BubbleWidth,
                    s.t(i18n(
                        "rune.display-options.max-bubble-width-0-unlimited",
                        "Макс. ширина пузыря (0 = без ограничения)",
                    )),
                ))
                .child(chat_visibility(s, v, "settings-chat-timestamps", true))
                .child(chat_visibility(s, v, "settings-chat-system", false))
                .child(structured_display(s, v, "settings-structured")),
        ))
        .child(sk::collapsible(
            s,
            "state",
            s.t(tr::ref_settings_general_state()),
            None,
            '\u{f013}',
            false,
            col()
                .gap(10.0)
                .child(sk::hint(s.t(tr::ref_settings_general_description())))
                .child(sk::value_row(
                    s.t(tr::ref_settings_core_status()),
                    s.t(core),
                ))
                .child(sk::value_row(
                    s.t(tr::ref_settings_revision()),
                    s.settings
                        .as_ref()
                        .map(|s| s.revision.to_string())
                        .unwrap_or_default(),
                ))
                .child(sk::value_row(
                    s.t(tr::ref_settings_preset_active()),
                    s.character_active_preset()
                        .map_or_else(|| "—".into(), |id| format!("#{}", id.0)),
                ))
                .child(sk::value_row(s.t(tr::ref_settings_saved_state()), saved)),
        ))
}
fn language(s: &State, layer: &mut Vec<El>) -> El {
    let translations = s.translations_read();
    let folder_binding = translations.binding;
    let options = s
        .catalog
        .languages()
        .into_iter()
        .map(|l| (l.locale, l.name))
        .collect::<Vec<_>>();
    let choices = options
        .iter()
        .map(|(id, name)| {
            ComboboxOption::new(
                id.as_str(),
                format!("{} — {name}", id.as_str().to_uppercase()),
            )
        })
        .collect::<Vec<_>>();
    let current = options
        .iter()
        .find(|(id, _)| id == &s.locale)
        .map(|(id, name)| format!("{} — {name}", id.as_str().to_uppercase()))
        .unwrap_or_else(|| s.locale.as_str().into());
    let trigger = sk::field_trigger(s, "language-value-trigger", current, None).w_full();
    let Some(read) = s.language_picker_read() else {
        return el();
    };
    let binding = read.binding;
    let selector = scoped_combobox::View {
        key: "settings-language",
        title: "Язык / Language".into(),
        search: s.t(tr::asr_search_languages()),
        empty: s.t(tr::hub_empty_filter()),
        current: Some(s.locale.as_str().into()),
        options: choices,
        trigger,
        width: 360.0,
        max_height: 280.0,
        disabled: !read.enabled,
        render_option: None,
    }
    .build(
        read.picker,
        move |s: &mut State| s.language_picker_at(binding),
        move |s: &mut State, id, _| {
            if let Some((locale, _)) = options.iter().find(|(locale, _)| locale.as_str() == id) {
                s.choose_language_at(binding, locale.clone());
            }
        },
        &kit(),
        layer,
    );
    col()
        .w_full()
        .gap(12.0)
        .child(sk::collapsible(
            s,
            "language",
            "Язык / Language".into(),
            Some(s.t(tr::ref_settings_language_select_description())),
            '\u{f0ac}',
            true,
            row()
                .w_full()
                .items_center()
                .gap(10.0)
                .child(sk::ink("Язык / Language").w(145.0))
                .child(col().grow(1.0).min_w(0.0).child(selector)),
        ))
        .child(sk::collapsible(
            s,
            "translations",
            s.t(tr::ref_settings_language_custom()),
            Some(s.t(tr::ref_settings_language_custom_desc())),
            '\u{f07c}',
            false,
            col()
                .gap(10.0)
                .child(sk::hint(s.t(tr::ref_settings_language_custom_help())))
                .child(
                    sk::button(
                        "settings-language-folder",
                        s.t(tr::ref_settings_language_folder()),
                        None,
                        false,
                        std::convert::identity,
                    )
                    .disabled(folder_binding.is_none())
                    .on_press(move |s: &mut State| {
                        if let Some(binding) = &folder_binding {
                            s.open_translations_folder_at(binding);
                        }
                    })
                    .build(),
                )
                .children(translations.startup_error.map(|error| {
                    let caption = s.t(tr::ref_settings_language_load_error());
                    label(format!("{caption}: {error}"), 12.0, 500.0, DANGER)
                        .key("settings-language-load-error")
                        .wrap()
                }))
                .children(translations.error.map(|error| {
                    let caption = s.t(tr::ref_settings_language_folder_error());
                    label(format!("{caption}: {error}"), 12.0, 500.0, DANGER)
                        .key("settings-language-folder-error")
                        .wrap()
                })),
        ))
}
fn voice_sets(s: &State, v: &AppSettings, layer: &mut Vec<El>) -> El {
    let id = |r: &neuromita::ai_runtime::voice_set::VoiceSetReference| {
        format!("{}@{}", r.id, r.revision)
    };
    let pending = s.pending_voice_set();
    let current = pending.or(v.speech.voice_set.as_ref()).map(id);
    let sets = s.voice_set_choices();
    let scope = s.voice_scope();
    let title = s.t(tr::settings_voice_set());
    let shown = sets
        .iter()
        .find(|choice| Some(&choice.key) == current.as_ref())
        .map(|choice| choice.title.clone())
        .unwrap_or_else(|| s.t(tr::settings_no_voice_set()));
    let loading = sk::voice_choices_loading(s);
    let trigger = if loading {
        sk::loading_field_trigger(s, "settings-voice-set-value-trigger")
    } else if pending.is_some() {
        sk::busy_field_trigger("settings-voice-set-value-trigger", shown, None)
    } else {
        let value = if s
            .model_catalog()
            .voice_inventory()
            .as_ref()
            .is_some_and(Result::is_err)
        {
            s.t(tr::settings_choices_unavailable())
        } else {
            shown
        };
        sk::field_trigger(s, "settings-voice-set-value-trigger", value, None)
    };
    let opts = sets
        .iter()
        .map(|choice| ComboboxOption::new(&choice.key, &choice.title))
        .collect::<Vec<_>>();
    col()
        .gap(6.0)
        .w_full()
        .child(sk::hint(title.clone()))
        .child(
            scoped_combobox::View {
                key: "settings-voice-set",
                title,
                current,
                options: opts,
                trigger,
                width: 360.0,
                max_height: 280.0,
                disabled: !s.voice_set_picker_enabled(scope),
                search: s.t(tr::asr_search_generic()),
                empty: s.t(tr::hub_empty_filter()),
                render_option: None,
            }
            .build(
                s.voice_set_picker(),
                move |s: &mut State| s.voice_set_picker_at(scope),
                move |s: &mut State, id, _| s.choose_voice_set_at(scope, id),
                &kit(),
                layer,
            ),
        )
}
fn voice_toggle(s: &State, v: &AppSettings, key: &str, title: String, field: VoiceToggle) -> El {
    let scope = s.voice_scope();
    let on = field.value(v);
    row()
        .w_full()
        .min_h(26.0)
        .items_center()
        .gap(10.0)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(sk::ink(title.clone()).wrap()),
        )
        .child(sk::switch_control(
            key,
            title,
            on,
            scope.is_some(),
            move |s| s.toggle_voice_at(scope, field, on),
        ))
}
fn voice(s: &State, v: &AppSettings, layer: &mut Vec<El>, animate: bool) -> El {
    let p = &v.speech.tts;
    let (wide_toolbar, two_columns) = rune::memo::layout_with("settings-scroll-voice", |r| {
        let width = r[2] - 12.0;
        (width >= 850.0, width >= 1050.0)
    })
    .unwrap_or((true, true));
    let enabled_hint = s.t(if p.enabled {
        tr::ref_voice_on()
    } else {
        tr::ref_voice_off()
    });
    let use_title = s.t(tr::ref_voice_enabled());
    use rune_kit::headless::{RadioGroup, RadioItem};
    let scope = s.voice_scope();
    let navigation_scope = s.voice_surface_scope();
    let methods = RadioGroup::new("settings-voice-methods")
        .label(s.t(i18n("rune.display-options.voice-backend", "Способ озвучки")))
        .orientation(rune::Orientation::Horizontal)
        .disabled(scope.is_none())
        .container(
            row()
                .key("settings-voice-methods")
                .size(332.0, 46.0)
                .padding(4.0)
                .gap(4.0)
                .radius(11.0)
                .fill(c(SETTINGS_FIELD))
                .border(1.0, c(SETTINGS_BORDER)),
        )
        .items(
            [
                (
                    TtsBackend::Telegram,
                    "telegram",
                    "Telegram".into(),
                    '\u{f1d8}',
                ),
                (
                    TtsBackend::Local,
                    "local",
                    s.t(tr::ref_voice_local()),
                    '\u{f108}',
                ),
                (TtsBackend::Api, "api", "API".into(), '\u{f0c2}'),
            ]
            .into_iter()
            .map(|(backend, key, title, icon)| {
                let selected = p.backend == backend;
                RadioItem::new(key, title.clone()).checked(selected).visual(
                    row()
                        .key(format!("settings-backend-{key}"))
                        .grow(1.0)
                        .min_w(match backend {
                            TtsBackend::Telegram => 104.0,
                            TtsBackend::Local => 120.0,
                            TtsBackend::Api => 76.0,
                        })
                        .px(12.0)
                        .h(36.0)
                        .radius(8.0)
                        .items_center()
                        .justify_center()
                        .gap(7.0)
                        .fill(c(if selected { ACCENT } else { TRANSPARENT }))
                        .hover_fill(c(SETTINGS_BUTTON_HOVER))
                        .child(sk::glyph(icon, 13.0, if selected { TEXT } else { MUTED }))
                        .child(label(
                            title,
                            12.0,
                            if selected { 700.0 } else { 500.0 },
                            if selected { TEXT } else { MUTED },
                        )),
                )
            }),
        )
        .on_select(move |s: &mut State, _, id| {
            let backend = match id {
                "telegram" => TtsBackend::Telegram,
                "local" => TtsBackend::Local,
                "api" => TtsBackend::Api,
                _ => return,
            };
            s.choose_voice_backend_at(scope, backend);
        })
        .build();
    let status =
        sk::status_pill("settings-voice-enabled-status", enabled_hint.clone(), MUTED).w(240.0);
    let toolbar = row()
        .w_full()
        .items_center()
        .gap(12.0)
        .child({
            let on = p.enabled;
            sk::switch_control(
                "settings-tts-enabled",
                use_title.clone(),
                on,
                scope.is_some(),
                move |s| s.toggle_voice_at(scope, VoiceToggle::Enabled, on),
            )
        })
        .child(
            col()
                .w(152.0)
                .gap(2.0)
                .child(label(use_title, 12.0, 700.0, TEXT))
                .child(label(enabled_hint, 10.0, 400.0, MUTED)),
        )
        .child(methods);
    let toolbar = if wide_toolbar {
        sk::card("settings-voice-toolbar", 0.0, 0.0)
            .h(70.0)
            .px(14.0)
            .justify_center()
            .child(toolbar.child(spacer()).child(status))
    } else {
        sk::card("settings-voice-toolbar", 14.0, 10.0)
            .child(toolbar)
            .child(status)
    };
    let phase = s.engine_ui.service(AiService::Tts);
    let (_, ready, starting) = s.local_tts_status();
    let (left, runtime_card) = if p.backend == TtsBackend::Local {
        let left = sk::card("settings-local-voice", 17.0, 12.0)
            .child(sk::heading(
                s.t(tr::ref_voice_local_title()),
                s.t(tr::ref_voice_local_description()),
                '\u{f2db}',
                false,
            ))
            .child(crate::desktop::components::speech_model_picker::view(
                s,
                AiService::Tts,
                layer,
            ))
            .child(voice_sets(s, v, layer))
            .child(voice_toggle(
                s,
                v,
                "settings-preload",
                s.t(tr::ref_voice_local_auto()),
                VoiceToggle::Preload,
            ))
            .child(voice_toggle(
                s,
                v,
                "settings-lazy",
                s.t(tr::ref_voice_local_lazy()),
                VoiceToggle::LazyInit,
            ))
            .child(
                sk::button_enabled(
                    "settings-restart-tts",
                    s.t(tr::ref_voice_local_restart()),
                    Some('\u{f021}'),
                    false,
                    s.local_tts_start_enabled(scope, true),
                    |visual| visual.w_full(),
                )
                .on_press(move |s: &mut State| s.start_local_tts_at(scope, true))
                .build(),
            )
            .child(
                sk::button(
                    "settings-open-engine",
                    s.t(tr::ref_voice_local_engine()),
                    Some('\u{f2db}'),
                    false,
                    |visual| visual.w_full(),
                )
                .disabled(navigation_scope.is_none())
                .on_press(move |s: &mut State| s.open_voice_engine_at(navigation_scope))
                .build(),
            );
        let (message, color) = if ready {
            (s.t(tr::ref_voice_local_ready()), SUCCESS)
        } else if starting {
            (s.t(tr::settings_starting()), SETTINGS_WARNING)
        } else if let Some(e) = &phase.last_error {
            (e.clone(), DANGER)
        } else {
            (s.t(tr::ref_voice_local_not_ready()), SETTINGS_WARNING)
        };
        let detail = phase
            .active_model
            .as_ref()
            .map(|m| s.t(tr::ref_voice_active_model().arg("model", m.plugin_id.clone())))
            .unwrap_or_else(|| s.t(tr::settings_stopped()));
        let mut diagnostics =
            crate::desktop::features::engine::WorkerDiagnostics::project(Some(phase));
        if !ready && !starting {
            diagnostics.error = None;
        } // Already shown in the status pill.
        let right = sk::card("settings-runtime", 17.0, 9.0)
            .min_h(214.0)
            .child(sk::heading(
                s.t(tr::ref_voice_local_status_title()),
                s.t(tr::ref_voice_local_status_hint()),
                '\u{f058}',
                false,
            ))
            .child(sk::status_pill("settings-tts-status", message, color))
            .child(sk::hint(detail))
            .children(crate::desktop::components::worker_diagnostics::lines(
                s,
                "tts-worker",
                diagnostics,
            ))
            .child(
                sk::button_enabled(
                    "settings-start-worker",
                    s.t(tr::ref_voice_local_initialize()),
                    Some('\u{f04b}'),
                    true,
                    s.local_tts_start_enabled(scope, false),
                    |visual| visual.w_full(),
                )
                .on_press(move |s: &mut State| s.start_local_tts_at(scope, false))
                .build(),
            )
            .child(sk::hint(s.t(tr::ref_voice_local_model_hint())));
        (left, right)
    } else if p.backend == TtsBackend::Telegram {
        super::voice_forms::telegram(s, v)
    } else {
        super::voice_forms::cloud(s, layer, animate)
    };
    let value = s.voice_volume_draft().unwrap_or(v.voice.volume.get());
    let mut k = kit();
    k.c.bg_accent = c(ACCENT);
    k.c.knob = c(TEXT);
    k.c.border_base = c(ACCENT);
    k.c.layer_03 = c(SETTINGS_FIELD_BORDER);
    let output = sk::card("settings-output", 16.0, 11.0)
        .min_h(155.0)
        .child(sk::heading(
            s.t(tr::ref_voice_output_title()),
            String::new(),
            '\u{f028}',
            false,
        ))
        .child(
            row()
                .key(format!("settings-volume-scope-{scope:?}"))
                .w_full()
                .h(28.0)
                .items_center()
                .gap(10.0)
                .child(sk::ink(s.t(tr::ref_voice_output_volume())).w(140.0))
                .child(
                    Slider::new("settings-volume", value as f32)
                        .range(0.0..=100.0)
                        .step(1.0)
                        .label(s.t(tr::ref_voice_output_volume()))
                        .hide_label()
                        .fill()
                        .value_text(format!("{value}%"))
                        .on_change(move |s: &mut State, val, done| {
                            s.change_voice_volume_at(scope, val, done)
                        })
                        .build(&k)
                        .disabled(scope.is_none()),
                )
                .child(
                    row()
                        .w(44.0)
                        .justify_end()
                        .child(sk::ink(format!("{value}%"))),
                ),
        )
        .child(voice_toggle(
            s,
            v,
            "settings-chat-voice",
            s.t(tr::ref_voice_output_chat()),
            VoiceToggle::Launcher,
        ));
    let mut right = col()
        .key("settings-voice-runtime-column")
        .gap(16.0)
        .child(runtime_card);
    if p.backend != TtsBackend::Telegram {
        right = right.child(output);
    }
    let columns = if two_columns {
        row()
            .w_full()
            .items_start()
            .gap(16.0)
            .child(
                col()
                    .key("settings-voice-editor-column")
                    .grow(0.6)
                    .min_w(0.0)
                    .child(left),
            )
            .child(right.grow(0.4).min_w(0.0))
    } else {
        col()
            .w_full()
            .gap(16.0)
            .child(
                col()
                    .key("settings-voice-editor-column")
                    .w_full()
                    .child(left),
            )
            .child(right.w_full())
    };
    col()
        .w_full()
        .gap(14.0)
        .pr(10.0)
        .pl(2.0)
        .child(toolbar)
        .child(columns)
}
fn section_header(s: &State, active: Tab) -> El {
    let (title, description) = match active {
        Tab::Mcp => (active.title(), tr::standard_mcp_desc()),
        Tab::General => (
            tr::ref_settings_general_title(),
            tr::ref_settings_general_pyqt_description(),
        ),
        Tab::Section(area) => match area {
            SettingsArea::Language => (
                tr::ref_settings_language_title(),
                tr::ref_settings_language_subtitle(),
            ),
            SettingsArea::Api => (
                tr::ref_settings_api_heading(),
                tr::ref_settings_api_subtitle(),
            ),
            SettingsArea::Characters => (
                tr::ref_settings_characters_title(),
                tr::ref_settings_characters_description(),
            ),
            SettingsArea::Voice => (tr::ref_voice_title(), tr::ref_voice_subtitle()),
            SettingsArea::Asr => (tr::ref_asr_title(), tr::ref_asr_description()),
            SettingsArea::AiEngine => (
                tr::ref_settings_ai_engine_title(),
                tr::ref_settings_ai_engine_description(),
            ),
            SettingsArea::Games => (
                tr::ref_settings_game_title(),
                tr::ref_settings_game_subtitle(),
            ),
            SettingsArea::Models => (
                tr::ref_settings_models_title(),
                tr::ref_settings_models_subtitle(),
            ),
            SettingsArea::Images => (
                tr::ref_settings_images_title(),
                tr::ref_settings_images_subtitle(),
            ),
            SettingsArea::Updates => (active.title(), tr::standard_updates_desc()),
            SettingsArea::Datasets => (active.title(), tr::standard_data_desc()),
        },
    };
    el().key("settings-section-header")
        .w_full()
        .min_w(0.0)
        .grid_columns(&[
            rune::GridTrack::new(0.0, 3.0),
            rune::GridTrack::new(0.0, 1.0),
        ])
        .gap(16.0)
        .items_center()
        .child(rune::memo(
            "settings-section-heading",
            (active.key(), s.locale.as_str()),
            || sk::heading(s.t(title), s.t(description), tab_icon(active), true),
        ))
        .child(sk::trailing_operation_feedback(
            "settings-operation-feedback",
            operation_status(s, active),
        ))
}
fn operation_status(s: &State, active: Tab) -> Option<sk::HeaderFeedback> {
    let api = matches!(active, Tab::Section(SettingsArea::Api));
    let api_error = api
        .then(|| s.api_ui.error.clone())
        .flatten()
        .or_else(|| (api && s.api_ui.conflict()).then(|| s.t(tr::api_conflict())));
    let persistence_error = s
        .settings
        .as_ref()
        .and_then(|snapshot| match &snapshot.persistence {
            PersistenceState::Failed { error, .. } => Some(error.to_string()),
            _ => None,
        });
    let errors = [
        error_message(s).map(str::to_owned),
        api_error,
        persistence_error,
    ]
    .into_iter()
    .flatten()
    .fold(Vec::new(), |mut errors, error| {
        if !errors.contains(&error) {
            errors.push(error);
        }
        errors
    });
    if !errors.is_empty() {
        return Some(sk::HeaderFeedback::Message(errors.join(" • "), DANGER));
    }
    if api && s.api_ui.busy() {
        return Some(sk::HeaderFeedback::Message(
            s.t(if s.api_ui.checking().is_some() {
                tr::api_checking()
            } else {
                tr::api_saving()
            }),
            MUTED,
        ));
    }
    if s.settings_save_pending() {
        return Some(sk::HeaderFeedback::Saving(s.t(tr::ref_settings_saving())));
    }
    None
}

fn page_header(s: &State, lease: super::super::shell_route::MountLease) -> El {
    rune::memo(
        "settings-page-header",
        (s.locale.as_str(), lease.epoch()),
        || {
            let header = col()
                .grow(1.0)
                .min_w(0.0)
                .gap(5.0)
                .child(
                    row()
                        .items_center()
                        .gap(10.0)
                        .h(32.0)
                        .child(sk::glyph('\u{f013}', 22.0, SETTINGS_HERO_ICON))
                        .child(label(s.t(Page::Settings.title()), 24.0, 800.0, TEXT)),
                )
                .child(label(s.t(tr::ref_settings_subtitle()), 12.0, 400.0, MUTED).wrap());
            let buttons = row()
                .items_center()
                .gap(10.0)
                .child(
                    sk::button(
                        "settings-guide",
                        s.t(tr::ref_sandbox_header_guide()),
                        None,
                        false,
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State| {
                        if s.admits_mount(lease) {
                            s.open_guide();
                        }
                    })
                    .build(),
                )
                .child(
                    sk::button(
                        "settings-wiki",
                        s.t(tr::ref_sandbox_header_wiki()),
                        None,
                        false,
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State| {
                        if s.admits_mount(lease) {
                            s.navigate(Page::Wiki);
                        }
                    })
                    .build(),
                )
                .child(
                    sk::button(
                        "settings-home",
                        s.t(tr::ref_sandbox_header_home()),
                        None,
                        false,
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State| {
                        if s.admits_mount(lease) {
                            s.navigate(Page::Home);
                        }
                    })
                    .build(),
                )
                .child(
                    sk::button(
                        "settings-updates",
                        s.t(tr::ref_settings_open_updates()),
                        None,
                        true,
                        std::convert::identity,
                    )
                    .on_press(|s: &mut State| {
                        s.select_settings_tab(Tab::Section(SettingsArea::Updates))
                    })
                    .build(),
                );
            row()
                .min_h(57.0)
                .px(4.0)
                .items_center()
                .gap(18.0)
                .child(header)
                .child(buttons)
        },
    )
}

pub fn view(s: &State, animate: bool) -> El {
    let Some(nav) = s.settings_navigation() else {
        return el();
    };
    let values = s.settings.as_ref().map(|s| &s.values);
    let active = nav.active;
    let mut layer = Vec::new();
    let content = match (active, values) {
        (Tab::Section(SettingsArea::Language), _) => language(s, &mut layer),
        (Tab::Section(SettingsArea::AiEngine), _) => super::engine::view(s),
        (_, None) => sk::hint(s.t(tr::settings_waiting())),
        (Tab::General, Some(v)) => general(s, v),
        (Tab::Mcp, Some(_)) => super::standard::mcp(s),
        (Tab::Section(SettingsArea::Voice), Some(v)) => voice(s, v, &mut layer, animate),
        (Tab::Section(SettingsArea::Asr), Some(v)) => super::asr::view(s, v, &mut layer),
        (Tab::Section(SettingsArea::Api), Some(_)) => super::api::view(s, &mut layer),
        (Tab::Section(SettingsArea::Characters), Some(_)) => super::characters::view(s, &mut layer),
        (Tab::Section(SettingsArea::Games), Some(v)) => super::standard::game(s, v),
        (Tab::Section(SettingsArea::Models), Some(v)) => super::standard::models(s, v, &mut layer),
        (Tab::Section(SettingsArea::Images), Some(v)) => super::standard::images(s, v, &mut layer),
        (Tab::Section(SettingsArea::Updates), Some(_)) => super::standard::updates(s),
        (Tab::Section(SettingsArea::Datasets), Some(_)) => {
            super::standard::dataset::overlay(s, &mut layer);
            super::standard::data(s)
        }
    };
    let mut workspace = col()
        .key("settings-workspace")
        .grow(1.0)
        .min_h(0.0)
        .min_w(0.0)
        .w_full()
        .radius(16.0)
        .fill(c(SETTINGS_WORKSPACE))
        .border(1.0, c(SETTINGS_BORDER))
        .padding(14.0)
        .gap(14.0)
        .child(tabs(s, &nav))
        .child(section_header(s, active));
    let section = if matches!(
        active,
        Tab::Section(SettingsArea::Api | SettingsArea::Characters)
    ) {
        content
    } else {
        col()
            .key(format!("settings-scroll-{}", active.key()))
            .grow(1.0)
            .min_h(0.0)
            .w_full()
            .scroll(ScrollSpec::default())
            .child(content)
    };
    workspace = workspace.child(
        col()
            .key("settings-section-content")
            .role("tabpanel")
            .labelled_by(format!("settings-tab-{}", active.key()))
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .dissolve()
            .child(
                super::super::navigation_content(
                    format!("settings-section-{}", active.key()),
                    section,
                )
                .grow(1.0),
            ),
    );
    let page = col()
        .key("page-settings")
        .w_full()
        .h_full()
        .px(28.0)
        .py(24.0)
        .gap(20.0)
        .fill(c(BACKGROUND))
        .child(page_header(s, nav.lease))
        .child(workspace);
    rune_kit::root(page, layer)
}
