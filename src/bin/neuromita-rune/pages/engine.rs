//! Native AI Engine settings. Shared card geometry and typed status projections.
use super::super::{
    engine_state::{EngineIntent, EngineRead, Maintenance},
    settings_kit as sk,
    state::State,
    strings as tr,
    theme::*,
};
use neuromita::{
    ai_runtime::{AiService, runtime_status::RuntimePhase},
    localization::i18n,
};
use rune::{El, col, el, row};

fn card(key: &str, icon: char, content: El) -> El {
    row()
        .key(key)
        .w_full()
        .min_w(0.0)
        .gap(16.0)
        .padding(20.0)
        .items_start()
        .radius(14.0)
        .fill(c("#111321"))
        .border(1.0, c(SETTINGS_BORDER))
        .child(
            el().size(44.0, 44.0)
                .radius(12.0)
                .fill(c(SETTINGS_ICON_BG))
                .border(1.0, c(SETTINGS_ICON_BORDER))
                .center()
                .child(sk::glyph(icon, 21.0, ICON)),
        )
        .child(content.grow(1.0).min_w(0.0))
}
fn title(text: String) -> El {
    label(text, 16.0, 750.0, TEXT).wrap()
}
fn subtitle(text: String) -> El {
    label(text, 12.0, 400.0, MUTED).wrap()
}
fn chip(text: impl Into<String>, kind: &str) -> El {
    let (bg, border, fg) = match kind {
        "gpu" | "success" => ("#43BE771F", "#50D2873D", "#A8F0C6"),
        "cuda" => ("#4A75E624", "#5B8BFF47", "#B9CFFF"),
        "warning" => ("#DC913A1F", "#F0A64A42", "#F3BD74"),
        _ => ("#FFFFFF0E", "#FFFFFF17", TEXT),
    };
    row()
        .h(24.0)
        .px(8.0)
        .radius(7.0)
        .fill(c(bg))
        .border(1.0, c(border))
        .center()
        .child(label(text, 11.0, 650.0, fg))
}
fn hardware(s: &State, ui: &EngineRead<'_>) -> El {
    let refresh = ui.live && !ui.refreshing && ui.hardware.is_some();
    let mut details = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(7.0)
        .child(title(s.t(tr::engine_hardware())))
        .child(subtitle(s.t(tr::engine_hardware_detail())));
    if ui.detecting {
        details = details.child(
            row()
                .gap(7.0)
                .items_center()
                .child(sk::glyph('\u{f110}', 14.0, ICON))
                .child(subtitle(s.t(tr::engine_detecting()))),
        );
    }
    if let Some(snapshot) = ui.hardware {
        if ui.stale {
            details = details.child(sk::hint(s.t(tr::engine_stale())));
        }
        if snapshot.devices.is_empty() {
            details = details.child(subtitle(s.t(if snapshot.errors.is_empty() {
                tr::engine_no_gpu()
            } else {
                tr::engine_hardware_unavailable()
            })));
        }
        for (i, d) in snapshot.devices.iter().enumerate() {
            let mut badges = row()
                .key(format!("engine-device-{i}"))
                .w_full()
                .min_w(0.0)
                .flex_wrap()
                .gap(6.0)
                .items_center()
                .child(label(&d.name, 12.0, 450.0, MUTED).wrap());
            for (value, kind) in [
                (d.vendor, "gpu"),
                (&d.cuda, "cuda"),
                (&d.capability, ""),
                (&d.memory, ""),
            ] {
                if !value.is_empty() && value != "Unknown" {
                    badges = badges.child(chip(value, kind));
                }
            }
            details = details.child(badges);
        }
        for error in &snapshot.errors {
            details = details.child(label(error, 12.0, 400.0, SETTINGS_WARNING).wrap());
        }
    } else if !ui.detecting {
        details = details.child(subtitle(s.t(tr::engine_hardware_unavailable())));
    }
    if let Some(error) = ui.hardware_error {
        details = details.child(label(error, 12.0, 400.0, DANGER).wrap());
    }
    let binding = ui.binding;
    let button = sk::button_enabled(
        "engine-refresh",
        String::new(),
        Some('\u{f2f1}'),
        false,
        refresh,
        |visual| visual.label(s.t(tr::engine_refresh())).size(32.0, 32.0),
    )
    .on_press(move |s: &mut State| s.engine_intent(binding, EngineIntent::Refresh))
    .build();
    card(
        "engine-hardware",
        '\u{f108}',
        row()
            .w_full()
            .gap(16.0)
            .items_center()
            .child(details)
            .child(button),
    )
    .min_h(116.0)
}
fn components(s: &State, ui: &EngineRead<'_>) -> El {
    let binding = ui.binding;
    let mut body = col()
        .gap(8.0)
        .child(title(s.t(tr::engine_components())))
        .child(subtitle(s.t(tr::engine_components_detail())));
    if ui.catalog.loaded {
        let available = &ui.catalog.backends;
        if available.is_empty() {
            body = body.child(sk::hint(s.t(tr::engine_backend_none())));
        } else {
            let mut badges = row().w_full().gap(6.0).flex_wrap().items_center();
            for (&name, &ready) in available {
                badges = badges.child(chip(
                    if ready {
                        name.to_owned()
                    } else {
                        format!("{name} · {}", s.t(tr::engine_dependency_missing()))
                    },
                    if ready { "gpu" } else { "warning" },
                ));
            }
            body = body
                .child(sk::hint(s.t(tr::engine_backends())))
                .child(badges);
        }
        if ui.catalog.discovery_error {
            body = body.child(label(
                s.t(tr::engine_worker_failed()),
                12.0,
                400.0,
                SETTINGS_WARNING,
            ));
        }
    } else if ui.live {
        body = body.child(sk::hint(s.t(tr::engine_catalog_wait())));
    }
    if let Some(error) = ui.catalog.error.as_deref() {
        body = body.child(label(error, 12.0, 400.0, SETTINGS_WARNING).wrap());
    }
    card(
        "engine-components",
        '\u{f1b3}',
        body.child(
            row().items_center().child(
                sk::button(
                    "engine-open-hub",
                    s.t(tr::engine_open_hub()),
                    Some('\u{f35d}'),
                    true,
                    |visual| visual.h(38.0),
                )
                .on_press(move |s: &mut State| s.engine_intent(binding, EngineIntent::OpenHub))
                .build(),
            ),
        ),
    )
    .min_h(128.0)
}
fn service(s: &State, ui: &EngineRead<'_>, name: &str, id: AiService) -> El {
    let status = ui.runtime.and_then(|runtime| runtime.services.get(&id));
    let phase = status.map(|v| v.phase);
    let (text, kind) = match phase {
        Some(RuntimePhase::Stopped) => (tr::settings_stopped(), ""),
        Some(RuntimePhase::Starting) => (tr::settings_starting(), "warning"),
        Some(RuntimePhase::WorkerRunning) => (tr::settings_worker_running(), "cuda"),
        Some(RuntimePhase::ModelReady) => (tr::settings_ready(), "success"),
        Some(RuntimePhase::Failed) => (tr::engine_worker_failed(), "warning"),
        None => (tr::engine_not_observed(), ""),
    };
    let mut result = col()
        .key(format!("engine-service-{name}"))
        .w_full()
        .min_w(0.0)
        .gap(4.0)
        .child(
            row()
                .w_full()
                .items_center()
                .gap(8.0)
                .child(label(name, 13.0, 650.0, TEXT))
                .child(chip(s.t(text), kind)),
        );
    if let Some(model) = status.and_then(|status| status.active_model.as_ref()) {
        result = result.child(subtitle(model.plugin_id.clone()));
    }
    result.children(crate::desktop::components::worker_diagnostics::lines(
        s,
        &format!("engine-service-{name}-feedback"),
        crate::desktop::features::engine::WorkerDiagnostics::project(status),
    ))
}
fn processes(s: &State, ui: &EngineRead<'_>) -> El {
    let status = if let Some(runtime) = ui.runtime {
        let n = runtime
            .services
            .values()
            .filter(|v| v.phase == RuntimePhase::ModelReady)
            .count();
        chip(
            s.t(tr::engine_ready_count().arg("count", n.to_string())),
            if n > 0 { "success" } else { "warning" },
        )
    } else {
        chip(
            s.t(if ui.live {
                tr::engine_runtime_wait()
            } else {
                tr::engine_unavailable()
            }),
            "warning",
        )
    };
    let body = col()
        .gap(10.0)
        .child(
            row()
                .w_full()
                .items_center()
                .gap(8.0)
                .child(title(s.t(tr::engine_process_mode())).grow(1.0))
                .child(status),
        )
        .child(subtitle(s.t(tr::engine_process_detail())))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .items_center()
                .child(
                    row()
                        .grow(1.0)
                        .min_w(0.0)
                        .min_h(38.0)
                        .px(12.0)
                        .radius(9.0)
                        .fill(c(SETTINGS_FIELD))
                        .border(1.0, c(SETTINGS_FIELD_BORDER))
                        .items_center()
                        .child(label(s.t(tr::engine_native_mode()), 12.0, 500.0, MUTED).wrap())
                        .child(spacer())
                        .child(sk::glyph('\u{f023}', 12.0, MUTED)),
                )
                .child(
                    sk::button_enabled(
                        "engine-mode-apply",
                        s.t(tr::engine_unavailable()),
                        None,
                        false,
                        false,
                        |visual| visual.w(128.0),
                    )
                    .build(),
                ),
        )
        .child(subtitle(s.t(tr::engine_native_detail())))
        .child(
            row().w_full().flex_wrap().gap(12.0).children(
                [
                    ("TTS", AiService::Tts),
                    ("ASR", AiService::Asr),
                    ("Beats", AiService::Beats),
                    ("RVC", AiService::VoiceConversion),
                ]
                .into_iter()
                .map(|(name, id)| col().grow(1.0).min_w(140.0).child(service(s, ui, name, id))),
            ),
        );
    card("engine-processes", '\u{f0e8}', body).min_h(178.0)
}
fn knowledge(s: &State, ui: &EngineRead<'_>) -> El {
    card(
        "engine-knowledge",
        '\u{f0c3}',
        col()
            .gap(8.0)
            .child(title(s.t(tr::engine_knowledge_workers())))
            .child(subtitle(s.t(tr::engine_knowledge_detail())))
            .child(service(s, ui, "Embedding", AiService::Embedding))
            .child(service(s, ui, "Reranker", AiService::Reranker)),
    )
}
fn maintenance(s: &State, ui: &EngineRead<'_>) -> El {
    let binding = ui.binding;
    let clean = s.t(i18n(
        "settings.ai-engine.cleanup-runtime",
        "Очистить неиспользуемые зависимости",
    ));
    let mut body = col()
        .w_full()
        .gap(10.0)
        .child(subtitle(s.t(tr::engine_cleanup_detail())))
        .child(sk::hint(s.t(tr::engine_cleanup_scope())));
    match ui.maintenance {
        Maintenance::Confirm => {
            body = body
                .child(sk::ink(s.t(tr::engine_cleanup_review())).wrap())
                .child(
                    row()
                        .gap(8.0)
                        .child(
                            sk::button_enabled(
                                "engine-clean-confirm",
                                s.t(tr::hub_confirm()),
                                None,
                                false,
                                ui.can_clean,
                                |visual| visual.fill(c("#DB4348")),
                            )
                            .on_press(move |s: &mut State| {
                                s.engine_intent(binding, EngineIntent::Confirm)
                            })
                            .build(),
                        )
                        .child(
                            sk::button(
                                "engine-clean-cancel",
                                s.t(tr::hub_cancel()),
                                None,
                                false,
                                std::convert::identity,
                            )
                            .on_press(move |s: &mut State| {
                                s.engine_intent(binding, EngineIntent::Cancel)
                            })
                            .build(),
                        ),
                );
        }
        other => {
            body = body.child(
                sk::button_enabled(
                    "engine-clean",
                    clean,
                    Some('\u{f1f8}'),
                    false,
                    ui.can_clean,
                    |visual| {
                        visual.w_full().fill(c(if ui.can_clean {
                            "#DB4348"
                        } else {
                            SETTINGS_BUTTON
                        }))
                    },
                )
                .on_press(move |s: &mut State| s.engine_intent(binding, EngineIntent::Review))
                .build(),
            );
            let status = match other {
                Maintenance::Running(_) => Some((s.t(tr::engine_cleanup_running()), MUTED)),
                Maintenance::Finished(Ok(0)) => Some((s.t(tr::engine_cleanup_empty()), SUCCESS)),
                Maintenance::Finished(Ok(n)) => Some((
                    s.t(tr::engine_cleanup_done().arg("count", n.to_string())),
                    SUCCESS,
                )),
                Maintenance::Finished(Err(error)) => Some((error.clone(), DANGER)),
                _ => None,
            };
            body = body.child(sk::operation_feedback("engine-cleanup-feedback", status));
        }
    }
    body = body.child(sk::operation_feedback(
        "engine-cleanup-blocked-feedback",
        ui.catalog
            .busy
            .then(|| (s.t(tr::engine_cleanup_blocked()), MUTED)),
    ));
    sk::collapsible(
        s,
        "engine-maintenance",
        s.t(tr::engine_maintenance()),
        None,
        '\u{f0ad}',
        true,
        body,
    )
}
pub(super) fn view(s: &State) -> El {
    let ui = s.engine_read();
    col()
        .key("engine-workspace")
        .w_full()
        .min_w(0.0)
        .gap(14.0)
        .pl(2.0)
        .pr(10.0)
        .child(hardware(s, &ui))
        .child(components(s, &ui))
        .child(processes(s, &ui))
        .child(knowledge(s, &ui))
        .child(maintenance(s, &ui))
}
