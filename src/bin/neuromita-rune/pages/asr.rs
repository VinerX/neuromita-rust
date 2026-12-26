//! ASR settings, with responsive layout and Core ownership.
use super::super::{
    features::speech::{AudioChoices, InputPicker as Select, Number, SettingToggle, device_key},
    settings_kit as sk,
    state::State,
    strings as tr,
    theme::*,
};
use crate::desktop::components::scoped_combobox;
use neuromita::{
    ai_runtime::{
        AiService, runtime_status::RuntimePhase, speech_languages::asr_language_capability,
    },
    audio::controller::SpeechSessionPhase,
    localization::{LocalizedText, i18n},
    settings::{AppSettings, AsrPreferences, AsrRecognitionMode},
};
use rune::{El, col, el, row};
use rune_kit::ComboboxOption;
use std::rc::Rc;

struct SelectField {
    kind: Select,
    title: String,
    options: Vec<ComboboxOption>,
    current: Option<String>,
    shown: String,
    enabled: bool,
}

fn select(s: &State, field: SelectField, layer: &mut Vec<El>) -> El {
    let SelectField {
        kind,
        title,
        options,
        current,
        shown,
        enabled,
    } = field;
    let search = s.t(match kind {
        Select::Device => tr::asr_search_devices(),
        Select::Language => tr::asr_search_languages(),
        _ => tr::asr_search_generic(),
    });
    let key = format!("{}-value", kind.key());
    let is_device = matches!(kind, Select::Device);
    let trigger = if is_device
        && current
            .as_ref()
            .is_some_and(|id| options.iter().any(|o| &o.id == id))
    {
        sk::field_trigger_with_overflow_help(s, &key, shown)
    } else {
        sk::field_trigger(s, &key, shown, None)
    };
    let kit = sk::form_kit();
    let navigation = s.navigation_epoch();
    let model = s
        .settings
        .as_ref()
        .and_then(|settings| settings.values.speech.asr_model.clone());
    let render_option = if is_device {
        let font = kit.ty.ui_compact;
        let color = kit.c.text_base;
        Some(Rc::new(move |option: &ComboboxOption, _: bool| {
            rune::text(&option.label)
                .font(font)
                .color(color)
                .truncate()
                .help_when_truncated(&option.label)
                .help_anchor(format!("settings-asr-device-option-{}", option.id))
                .help_above()
        }) as Rc<dyn Fn(&ComboboxOption, bool) -> El>)
    } else {
        None
    };
    scoped_combobox::View {
        key: kind.key(),
        title,
        search,
        empty: s.t(tr::hub_empty_filter()),
        current,
        disabled: !enabled || options.is_empty() || s.settings_locked(),
        options,
        trigger,
        width: 320.0,
        max_height: 280.0,
        render_option,
    }
    .build(
        s.speech.picker_binding(kind),
        move |s: &mut State| s.speech_input_combo_at(navigation, kind),
        move |s: &mut State, id, _| s.choose_speech_input(navigation, kind, model.as_ref(), id),
        &kit,
        layer,
    )
}

fn top(title: String, control: El) -> El {
    col()
        .gap(7.0)
        .min_w(0.0)
        .child(label(title, 12.0, 400.0, MUTED).h(18.0))
        .child(control)
}
fn refresh(s: &State, key: &str, title: LocalizedText) -> El {
    let epoch = s.navigation_epoch();
    sk::button_enabled(
        key,
        String::new(),
        Some('\u{f021}'),
        false,
        !s.preview && !s.settings_locked(),
        |visual| visual.label(s.t(title)).w(38.0),
    )
    .on_press(move |s: &mut State| s.refresh_speech_inventory_at(epoch))
    .build()
}
fn toolbar(s: &State, v: &AppSettings, available: bool, wide: bool, layer: &mut Vec<El>) -> El {
    let p = &v.speech.asr;
    let epoch = s.navigation_epoch();
    let phase = s.engine_ui.service(AiService::Asr);
    let session = s.speech.session();
    let worker = match phase.phase {
        RuntimePhase::Stopped => s.t(tr::settings_stopped()),
        RuntimePhase::Starting => s.t(tr::settings_starting()),
        RuntimePhase::WorkerRunning => s.t(tr::settings_worker_running()),
        RuntimePhase::ModelReady => s.t(tr::settings_ready()),
        RuntimePhase::Failed => s.t(tr::hub_not_ready()),
    };
    let worker = if let Some(model) = phase.active_model.as_ref() {
        format!("{worker}: {}", model.plugin_id)
    } else {
        worker
    };
    let capture = s.t(match session.phase {
        SpeechSessionPhase::Stopped => tr::ref_asr_session_stopped(),
        SpeechSessionPhase::Starting => tr::ref_asr_session_starting(),
        SpeechSessionPhase::Listening => tr::ref_asr_session_listening(),
        SpeechSessionPhase::Stopping => tr::ref_asr_session_stopping(),
        SpeechSessionPhase::Failed => tr::ref_asr_session_failed(),
    });
    let failed = session.phase == SpeechSessionPhase::Failed
        || phase.phase == RuntimePhase::Failed
        || session.last_error.is_some()
        || phase.last_error.is_some();
    let idle = session.phase == SpeechSessionPhase::Stopped && phase.phase == RuntimePhase::Stopped;
    let color = if failed {
        SETTINGS_ASR_DANGER
    } else if phase.phase == RuntimePhase::ModelReady {
        SUCCESS
    } else if idle {
        MUTED
    } else {
        ACCENT
    };
    let session_error = session.last_error.as_deref().unwrap_or_default();
    let timeout = neuromita::audio::controller::asr_timeout_details(session_error);
    let asr_failed = session_error.starts_with("ASR failed:");
    let message = if session_error == "ASR recovering; recording remains open" {
        s.t(tr::ref_asr_capture_recovering())
    } else if session_error == "ASR unavailable; reinitialize before another recording" {
        s.t(tr::ref_asr_capture_rearm())
    } else if timeout.is_some() {
        s.t(tr::ref_asr_worker_timeout())
    } else if asr_failed || phase.phase == RuntimePhase::Failed {
        s.t(tr::ref_asr_worker_failed())
    } else if idle && !failed {
        s.t(tr::ref_asr_status_unavailable())
    } else {
        format!("{capture}, {worker}")
    };
    let title = s.t(tr::ref_asr_active());
    let enabled = row()
        .grow(1.0)
        .min_w(0.0)
        .gap(12.0)
        .items_center()
        .child(sk::switch_control(
            "settings-asr-enabled",
            title.clone(),
            p.enabled,
            (available || p.enabled) && !s.settings_locked(),
            {
                let enabled = p.enabled;
                move |s: &mut State| s.toggle_asr_at(epoch, SettingToggle::Enabled, enabled)
            },
        ))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(label(title, 13.0, 650.0, TEXT))
                .child(
                    label(
                        s.t(if p.enabled {
                            tr::ref_asr_recognition_enabled()
                        } else {
                            tr::ref_asr_recognition_disabled()
                        }),
                        12.0,
                        400.0,
                        MUTED,
                    )
                    .wrap(),
                ),
        );
    let status = row()
        .grow(2.0)
        .min_w(0.0)
        .items_center()
        .gap(10.0)
        .child(sk::hint(s.t(tr::ref_asr_status())))
        .child(
            row()
                .key("settings-asr-status")
                .grow(1.0)
                .min_w(0.0)
                .h(38.0)
                .radius(9.0)
                .px(12.0)
                .gap(8.0)
                .items_center()
                .fill(c(color).alpha(0.10))
                .border(1.0, c(color).alpha(0.35))
                .child(el().size(9.0, 9.0).radius(5.0).fill(c(color)))
                .child(label(message, 12.0, 400.0, color).truncate().grow(1.0)),
        )
        .child(
            sk::button_enabled(
                "settings-asr-restart",
                s.t(tr::ref_asr_restart()),
                Some('\u{f2f9}'),
                false,
                !s.preview
                    && available
                    && p.enabled
                    && phase.phase != RuntimePhase::Starting
                    && !s.settings_locked(),
                std::convert::identity,
            )
            .on_press(move |s: &mut State| s.restart_asr_at(epoch))
            .build(),
        );
    let mut card = sk::card("settings-asr-toolbar", 16.0, 9.0).child(if wide {
        row()
            .h(44.0)
            .items_center()
            .gap(15.0)
            .child(enabled)
            .child(status)
    } else {
        col().gap(10.0).child(enabled).child(status)
    });
    if failed {
        let detail = timeout.map_or_else(
            || s.t(tr::ref_asr_diagnostic_log()),
            |(operation, seconds)| {
                format!(
                    "{operation}: {seconds} s. {}",
                    s.t(tr::ref_asr_diagnostic_log())
                )
            },
        );
        card = card.child(label(detail, 12.0, 400.0, SETTINGS_ASR_DANGER).wrap());
    }
    card = card.children(crate::desktop::components::worker_diagnostics::lines(
        s,
        "asr-worker",
        crate::desktop::features::engine::WorkerDiagnostics::project(Some(phase)),
    ));
    if p.input_mode == "push_to_talk" {
        let available = s.ptt_available();
        card = card.child(crate::desktop::components::ptt_control::bind(
            sk::button_visual(
                "settings-asr-ptt",
                s.t(tr::ref_asr_ptt()),
                None,
                false,
                available,
            )
            .w_full(),
            available,
            s.ptt_scope(),
            State::ptt_press,
            State::ptt_release,
        ));
    }
    let model = row()
        .w_full()
        .min_w(0.0)
        .items_end()
        .gap(7.0)
        .child(col().grow(1.0).min_w(0.0).child(
            crate::desktop::components::speech_model_picker::view(s, AiService::Asr, layer),
        ))
        .child(refresh(
            s,
            "settings-asr-refresh-models",
            tr::ref_asr_refresh_models(),
        ))
        .child(
            sk::button(
                "settings-asr-catalog",
                s.t(tr::ref_asr_catalog()),
                Some('\u{f1b3}'),
                false,
                std::convert::identity,
            )
            .on_press({
                let epoch = s.navigation_epoch();
                move |s: &mut State| s.open_asr_catalog_at(epoch)
            })
            .build(),
        );
    let AudioChoices {
        devices,
        backends,
        selected_name,
        inventory_empty,
    } = AudioChoices::project(s.speech.devices(), p);
    let device_title = s.t(tr::ref_asr_input_device());
    let device = row()
        .w_full()
        .min_w(0.0)
        .items_end()
        .gap(7.0)
        .child(
            top(
                device_title.clone(),
                select(
                    s,
                    SelectField {
                        kind: Select::Device,
                        title: device_title,
                        options: devices,
                        current: Some(device_key(&p.audio_backend, &p.device_id)),
                        shown: selected_name.unwrap_or_else(|| {
                            s.t(if inventory_empty {
                                tr::ref_asr_device_empty()
                            } else {
                                tr::ref_asr_device_choose()
                            })
                        }),
                        enabled: true,
                    },
                    layer,
                ),
            )
            .grow(1.0),
        )
        .child(refresh(
            s,
            "settings-asr-refresh-devices",
            tr::ref_asr_refresh_devices(),
        ));
    let backend_title = s.t(tr::ref_asr_audio_backend());
    let backend = top(
        backend_title.clone(),
        select(
            s,
            SelectField {
                kind: Select::Backend,
                title: backend_title,
                options: backends,
                current: Some(p.audio_backend.clone()),
                shown: if p.audio_backend.is_empty() {
                    "—".into()
                } else {
                    p.audio_backend.clone()
                },
                enabled: true,
            },
            layer,
        ),
    );
    let fields = if wide {
        col()
            .grid_columns(&[
                rune::GridTrack::new(0.0, 3.4),
                rune::GridTrack::new(0.0, 2.5),
                rune::GridTrack::new(0.0, 1.0),
            ])
            .gap(14.0)
            .items_end()
    } else {
        col().gap(12.0)
    };
    card.child(divider()).child(
        fields
            .key("settings-asr-pickers")
            .w_full()
            .child(model)
            .child(device)
            .child(backend.w_full()),
    )
}
fn check(
    s: &State,
    key: &str,
    title: LocalizedText,
    hint: LocalizedText,
    icon: char,
    on: bool,
    field: SettingToggle,
) -> El {
    let title = s.t(title);
    let epoch = s.navigation_epoch();
    sk::icon_setting_row(
        &format!("{key}-row"),
        title.clone(),
        s.t(hint),
        icon,
        sk::checkbox_for(
            key,
            title,
            on,
            !s.settings_locked(),
            move |s: &mut State| s.toggle_asr_at(epoch, field, on),
        ),
    )
}
fn numeric(s: &State, n: Number, title: LocalizedText, hint: LocalizedText, icon: char) -> El {
    let key = format!("settings-asr-{}", n.key());
    let title = s.t(title);
    let enabled = s.asr_number_enabled(n);
    let epoch = s.navigation_epoch();
    let control = sk::spinbox_scoped(
        s.speech.number(n),
        &key,
        &title,
        enabled,
        move |s: &mut State| s.asr_number_edit(epoch, n),
        move |s: &mut State, step| s.commit_asr_number_at(epoch, n, step),
    );
    sk::icon_setting_row(&key, title, s.t(hint), icon, control)
}
fn behavior(s: &State, p: &AsrPreferences, layer: &mut Vec<El>) -> El {
    let (send_title, send_note) = if p.delayed_send {
        (
            i18n("rune.asr.auto-send", "Автоотправка"),
            i18n(
                "rune.asr.auto-send-delay-note",
                "После паузы сообщение отправится автоматически. Если выключить автоотправку, текст останется в черновике.",
            ),
        )
    } else {
        (tr::ref_asr_instant(), tr::ref_asr_instant_note())
    };
    let mut card = sk::card("settings-asr-behavior", 16.0, 9.0)
        .child(sk::heading(
            s.t(tr::ref_asr_behavior()),
            String::new(),
            '\u{f1de}',
            false,
        ))
        .child(check(
            s,
            "settings-instant",
            send_title,
            send_note,
            '\u{f0e7}',
            p.instant_send,
            SettingToggle::InstantSend,
        ))
        .child(check(
            s,
            "settings-delayed",
            tr::ref_asr_delay(),
            tr::ref_asr_delay_note(),
            '\u{f017}',
            p.delayed_send,
            SettingToggle::DelayedSend,
        ));
    if p.delayed_send {
        card = card.child(numeric(
            s,
            Number::Delay,
            tr::ref_asr_pause(),
            tr::ref_asr_pause_note(),
            '\u{f252}',
        ));
    }
    let modes = [
        ("radio", tr::ref_asr_radio()),
        ("continuous", tr::ref_asr_continuous()),
        ("push_to_talk", tr::ref_asr_push_to_talk()),
    ];
    let shown = modes
        .iter()
        .find(|(id, _)| *id == p.input_mode)
        .map(|(_, t)| s.t(t.clone()))
        .unwrap_or_else(|| p.input_mode.clone());
    let mode_title = s.t(tr::ref_asr_input_mode());
    card.child(check(
        s,
        "settings-merge",
        tr::ref_asr_merge_chat(),
        tr::ref_asr_merge_chat_note(),
        '\u{f4ad}',
        p.merge_chat,
        SettingToggle::MergeChat,
    ))
    .child(check(
        s,
        "settings-pause",
        tr::ref_asr_pause_speaking(),
        tr::ref_asr_pause_speaking_note(),
        '\u{f04c}',
        p.pause_while_speaking,
        SettingToggle::PauseSpeaking,
    ))
    .child(sk::icon_setting_row(
        "settings-asr-input-mode-row",
        mode_title.clone(),
        s.t(tr::ref_asr_input_mode_note()),
        '\u{f11c}',
        col().w(215.0).child(select(
            s,
            SelectField {
                kind: Select::Mode,
                title: mode_title,
                options: modes
                    .into_iter()
                    .map(|(id, t)| ComboboxOption::new(id, s.t(t)))
                    .collect(),
                current: Some(p.input_mode.clone()),
                shown,
                enabled: true,
            },
            layer,
        )),
    ))
    .child(sk::hint(s.t(i18n(
        "rune.asr.sandbox-vad-note",
        "Кнопка микрофона в чате включает автоматическое определение речи (VAD) при любом режиме ввода. Повторное нажатие останавливает запись.",
    ))))
}

fn recognition(s: &State, p: &AsrPreferences, available: bool, layer: &mut Vec<El>) -> El {
    let model_id = s
        .settings
        .as_ref()
        .and_then(|settings| settings.values.speech.selected_model_id(AiService::Asr))
        .unwrap_or_default();
    let capability = asr_language_capability(model_id);
    let current = capability.map(|c| {
        p.model_languages
            .get(model_id)
            .cloned()
            .unwrap_or_else(|| c.default.clone())
    });
    let current_label = capability
        .and_then(|c| c.choices.iter().find(|o| Some(&o.id) == current.as_ref()))
        .map(|o| o.label.clone())
        .unwrap_or_else(|| s.t(tr::ref_asr_language_choose()));
    let options = capability
        .map(|c| {
            c.choices
                .iter()
                .map(|o| ComboboxOption::new(&o.id, &o.label))
                .collect()
        })
        .unwrap_or_default();
    let title = s.t(tr::ref_asr_language());
    let support = s.asr_streaming_support();
    let mode_title = s.t(tr::asr_recognition_mode());
    let batch = s.t(tr::asr_recognition_batch());
    let streaming = s.t(tr::asr_recognition_streaming());
    let (selected, shown) = match p.recognition_mode {
        AsrRecognitionMode::Batch => ("batch", batch.clone()),
        AsrRecognitionMode::Streaming => ("streaming", streaming.clone()),
    };
    let mut stream_option = ComboboxOption::new("streaming", streaming);
    stream_option.disabled = support != Some(true);
    let note = s.t(match support {
        Some(true) => tr::asr_recognition_streaming_note(),
        Some(false) => tr::asr_recognition_unsupported(),
        None => tr::asr_recognition_unknown(),
    });
    let mut card = sk::card("settings-asr-recognition", 16.0, 9.0)
        .child(sk::heading(
            s.t(tr::ref_asr_parameters()),
            String::new(),
            '\u{f83e}',
            false,
        ))
        .child(sk::icon_setting_row(
            "settings-asr-recognition-mode-row",
            mode_title.clone(),
            note,
            '\u{f130}',
            col().w(180.0).child(select(
                s,
                SelectField {
                    kind: Select::Recognition,
                    title: mode_title,
                    options: vec![ComboboxOption::new("batch", batch), stream_option],
                    current: Some(selected.into()),
                    shown,
                    enabled: true,
                },
                layer,
            )),
        ))
        .child(check(
            s,
            "settings-asr-confirm-streamed",
            match p.recognition_mode {
                AsrRecognitionMode::Batch => i18n(
                    "rune.asr.confirm-streaming-only",
                    "Подтверждать текст только в потоковом режиме",
                ),
                AsrRecognitionMode::Streaming => tr::asr_confirm_streamed_text(),
            },
            tr::asr_confirm_streamed_text_note(),
            '\u{f00c}',
            p.confirm_streamed_text,
            SettingToggle::ConfirmStreamedText,
        ))
        .child(top(
            title.clone(),
            select(
                s,
                SelectField {
                    kind: Select::Language,
                    title,
                    options,
                    current,
                    shown: current_label,
                    enabled: available,
                },
                layer,
            ),
        ))
        .child(sk::hint(s.t(tr::ref_asr_language_note())))
        .child(sk::hint(
            capability
                .filter(|_| available)
                .map(|c| c.hint.clone())
                .unwrap_or_else(|| s.t(tr::ref_asr_language_choose())),
        ))
        .child(sk::icon_setting_row(
            "settings-asr-sample-rate",
            s.t(tr::ref_asr_sample_rate()),
            s.t(tr::ref_asr_sample_rate_note()),
            '\u{f83e}',
            row()
                .w(110.0)
                .h(36.0)
                .radius(8.0)
                .fill(c(SETTINGS_FIELD))
                .border(1.0, c(SETTINGS_BORDER))
                .px(8.0)
                .items_center()
                .child(sk::ink("16000")),
        ));
    for (n, title, hint, icon) in [
        (
            Number::Chunk,
            tr::ref_asr_chunk(),
            tr::ref_asr_chunk_note(),
            '\u{f1c0}',
        ),
        (
            Number::Threshold,
            tr::ref_asr_threshold(),
            tr::ref_asr_threshold_note(),
            '\u{f83e}',
        ),
        (
            Number::Silence,
            tr::ref_asr_silence(),
            tr::ref_asr_silence_note(),
            '\u{f017}',
        ),
        (
            Number::PreBuffer,
            tr::ref_asr_pre_buffer(),
            tr::ref_asr_pre_buffer_note(),
            '\u{f04a}',
        ),
        (
            Number::MaxSpeech,
            tr::ref_asr_max_speech(),
            tr::ref_asr_max_speech_note(),
            '\u{f253}',
        ),
        (
            Number::MinSpeech,
            tr::ref_asr_min_speech(),
            tr::ref_asr_min_speech_note(),
            '\u{f0b0}',
        ),
    ] {
        card = card.child(numeric(s, n, title, hint, icon));
    }
    let epoch = s.navigation_epoch();
    card.child(
        row()
            .gap(8.0)
            .child(
                sk::button_enabled(
                    "settings-asr-apply",
                    s.t(tr::ref_asr_apply()),
                    Some('\u{f00c}'),
                    false,
                    s.asr_apply_enabled(),
                    |visual| visual.grow(1.0),
                )
                .on_press(move |s: &mut State| s.apply_asr_numbers_at(epoch))
                .build(),
            )
            .child(
                sk::button_enabled(
                    "settings-asr-reset",
                    s.t(tr::ref_asr_reset()),
                    Some('\u{f0e2}'),
                    false,
                    false,
                    |visual| visual.grow(1.0),
                )
                .build(),
            ),
    )
}
fn monitor(s: &State, p: &AsrPreferences) -> El {
    let m = s.speech.monitor();
    let generation = m.generation();
    let selected = s
        .speech
        .devices()
        .iter()
        .any(|d| d.id == p.device_id && d.backend == p.audio_backend);
    let locked = s.settings_locked();
    let epoch = s.navigation_epoch();
    rune::region_with(
        "settings-asr-monitor",
        (
            s.locale.as_str(),
            s.preview,
            locked,
            selected,
            &p.audio_backend,
            &p.device_id,
            epoch,
            generation,
        ),
        || {
            let running = m.status.running;
            let meter = m.meter.clone();
            let can_test = !s.preview && (running || (selected && !locked));
            let backend = p.audio_backend.clone();
            let device = p.device_id.clone();
            sk::card("settings-asr-monitor", 16.0, 9.0)
                .child(
                    row()
                        .gap(12.0)
                        .items_center()
                        .child(
                            sk::heading(
                                s.t(tr::ref_asr_microphone_level()),
                                s.t(tr::ref_asr_monitor_note()),
                                '\u{f130}',
                                false,
                            )
                            .grow(1.0),
                        )
                        .child(
                            sk::button_enabled(
                                "settings-asr-test-mic",
                                s.t(if running {
                                    tr::ref_asr_monitor_stop()
                                } else {
                                    tr::ref_asr_monitor_start()
                                }),
                                Some('\u{f025}'),
                                false,
                                can_test,
                                std::convert::identity,
                            )
                            .on_press(move |s: &mut State| {
                                if s.speech.monitor().generation() == generation {
                                    s.microphone_test_at(epoch, running, &backend, &device)
                                }
                            })
                            .build(),
                        ),
                )
                .child(
                    rune::canvas_with_live(m.meter.revision(), move |[w, h], _, mut shape| {
                        let [level, peak] = meter.sample();
                        let segments = ((w / 9.0).floor() as usize).clamp(12, 120);
                        let step = w / segments as f32;
                        for i in 0..segments {
                            let lit = (i + 1) * 100 <= level as usize * segments;
                            let marker = peak > 0
                                && i * 100 < peak as usize * segments
                                && (i + 1) * 100 >= peak as usize * segments;
                            let color = if marker {
                                c(TEXT)
                            } else if lit {
                                c(ACCENT)
                            } else {
                                c(MUTED).alpha(0.16)
                            };
                            shape = shape.rounded_rect(
                                [
                                    i as f32 * step + 1.0,
                                    6.0,
                                    (step - 3.0).max(0.0),
                                    (h - 12.0).max(0.0),
                                ],
                                3.0,
                                color,
                            );
                        }
                        shape
                    })
                    .key("settings-asr-meter")
                    .w_full()
                    .h(30.0)
                    .a11y_hidden(),
                )
                .child(sk::hint(m.status.error.clone().unwrap_or_else(|| {
                    if m.status.device.is_empty() {
                        s.t(tr::ref_asr_monitor_no_device())
                    } else {
                        m.status.device.clone()
                    }
                })))
        },
    )
}
pub fn view(s: &State, v: &AppSettings, layer: &mut Vec<El>) -> El {
    let (wide, wide_toolbar) =
        rune::memo::layout_with("settings-scroll-asr", |r| (r[2] >= 850.0, r[2] >= 1000.0))
            .unwrap_or((true, true));
    let available = s.asr_model_ready(v);
    let p = &v.speech.asr;
    let toolbar = toolbar(s, v, available, wide_toolbar, layer);
    let behavior = behavior(s, p, layer);
    let recognition = recognition(s, p, available, layer);
    col()
        .w_full()
        .gap(14.0)
        .child(toolbar)
        .child(if wide {
            row()
                .w_full()
                .items_start()
                .gap(14.0)
                .child(col().grow(1.0).min_w(0.0).child(behavior))
                .child(col().grow(1.0).min_w(0.0).child(recognition))
        } else {
            col().gap(14.0).child(behavior).child(recognition)
        })
        .child(
            s.speech
                .monitor()
                .region
                .view("asr-monitor-region", |s: &State, _| {
                    match s.settings.as_ref() {
                        Some(settings) => monitor(s, &settings.values.speech.asr),
                        None => el(),
                    }
                })
                .w_full(),
        )
}
