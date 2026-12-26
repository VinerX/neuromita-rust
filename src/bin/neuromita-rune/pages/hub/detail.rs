//! Model parameters are a compact projection of the native catalog. All mutations retain Core admission.
use super::{
    ACCENT, ACCENT_SOFT, Align, BORDER, CONTROL, DANGER, El, MUTED, PANEL, SETTINGS_BUTTON_HOVER,
    SETTINGS_FIELD, SETTINGS_FIELD_BORDER, SUBTLE, SUCCESS, ScrollSpec, Side, State, TEXT,
    TRANSPARENT, body, button, c, col, divider, el, field, label, language_name, mb, primary,
    primary_enabled, row, tr,
};
use crate::desktop::{
    hub_state::{Confirm, DetailMenu, DetailTab},
    model_catalog::{Model, Package, Receipt},
    settings_kit as sk,
};
use neuromita::localization::i18n;
use neuromita::{
    ai_runtime::AiService,
    character::{CharacterId, character_definition},
    settings::InferenceParameter,
};

struct OptionRow {
    id: String,
    title: String,
    detail: String,
    enabled: bool,
    backend: Option<neuromita::ai_runtime::native_model::NativeBackend>,
    install: Option<neuromita::ai_runtime::native_worker_package::WorkerBackendDependency>,
}
impl OptionRow {
    fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            detail: String::new(),
            enabled: true,
            backend: None,
            install: None,
        }
    }
}
fn backend_icon(s: &State, backend: neuromita::ai_runtime::native_model::NativeBackend) -> El {
    use neuromita::ai_runtime::native_model::NativeBackend::*;
    if matches!(backend, Cuda | Trt) {
        return s.assets.icon("backend-nvidia", 17.0, "#76B900");
    }
    let glyph = match backend {
        Wgpu => '\u{f1b3}',
        Onnx => '\u{f542}',
        _ => '\u{f2db}',
    };
    el().size(17.0, 17.0)
        .center()
        .child(sk::glyph(glyph, 13.0, MUTED))
}
struct SelectorSpec<'a> {
    menu: DetailMenu,
    key: &'static str,
    title: String,
    current: Option<&'a str>,
    options: Vec<OptionRow>,
    width: f32,
}

fn selector(
    s: &State,
    spec: SelectorSpec<'_>,
    choose: impl Fn(&mut State, &str) + Clone + 'static,
    layer: &mut Vec<El>,
) -> El {
    let SelectorSpec {
        menu,
        key,
        title,
        current,
        options,
        width,
    } = spec;
    use rune_kit::headless::{Button, Listbox, ListboxItem};
    let enabled = !s.hub.locked() && options.iter().any(|o| o.enabled || o.install.is_some());
    let open = s.hub.browser().detail_menu() == Some(menu) && enabled;
    let scope = s.hub.detail_scope();
    let toggle_scope = scope.clone();
    let epoch = s.navigation_epoch();
    let chosen = options.iter().find(|o| Some(o.id.as_str()) == current);
    let value = chosen.map(|o| o.title.as_str()).unwrap_or("—");
    let visual = row()
        .key(key)
        .w(width)
        .min_w(0.0)
        .h(34.0)
        .radius(8.0)
        .px(10.0)
        .gap(8.0)
        .items_center()
        .fill(c(SETTINGS_FIELD))
        .border(1.0, c(SETTINGS_FIELD_BORDER))
        .hover_fill(c(SETTINGS_BUTTON_HOVER))
        .children(chosen.and_then(|o| o.backend).map(|b| backend_icon(s, b)))
        .child(
            label(value, 13.0, 550.0, TEXT)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .child(sk::glyph('\u{f078}', 10.0, MUTED));
    let trigger = Button::new(visual)
        .label(title.clone())
        .expanded(open)
        .has_popup(rune::HasPopup::Dialog)
        .controls(format!("{key}-menu"))
        .disabled(!enabled)
        .on_press(move |s: &mut State| {
            if s.hub_admits_detail(epoch, &toggle_scope) {
                s.hub
                    .set_detail_menu((s.hub.browser().detail_menu() != Some(menu)).then_some(menu));
            }
        })
        .build();
    if open {
        let choose_scope = scope.clone();
        let close_scope = scope.clone();
        let mut actions = Vec::new();
        let mut items = Vec::with_capacity(options.len());
        for o in options {
            let checked = current == Some(o.id.as_str());
            if let Some((backend, dep)) = o.backend.zip(o.install) {
                let install_scope = scope.clone();
                let action_title = format!("{} {}", s.t(tr::hub_install()), o.title);
                actions.push(
                    row()
                        .key(format!("{key}-install-row-{}", backend.as_str()))
                        .w_full()
                        .min_h(34.0)
                        .items_center()
                        .gap(8.0)
                        .px(8.0)
                        .child(backend_icon(s, backend))
                        .child(
                            label(&o.title, 12.0, 500.0, TEXT)
                                .grow(1.0)
                                .min_w(0.0)
                                .wrap(),
                        )
                        .child(
                            sk::button_enabled(
                                &format!("{key}-install-{}", backend.as_str()),
                                s.t(tr::hub_install()),
                                None,
                                false,
                                true,
                                |visual| visual.label(action_title).h(30.0),
                            )
                            .on_press(move |s: &mut State| {
                                if s.hub.browser().detail_menu() == Some(menu)
                                    && s.hub_admits_detail(epoch, &install_scope)
                                {
                                    s.hub.request_backend_install(backend, dep);
                                }
                            })
                            .build(),
                        ),
                );
            }
            let visual = row()
                .w_full()
                .min_w(0.0)
                .min_h(34.0)
                .px(8.0)
                .gap(8.0)
                .items_center()
                .radius(6.0)
                .fill(c(if checked { ACCENT_SOFT } else { TRANSPARENT }))
                .focus_highlight(c(SETTINGS_BUTTON_HOVER))
                .children(o.backend.map(|b| backend_icon(s, b)))
                .child(
                    label(
                        &o.title,
                        12.0,
                        if checked { 650.0 } else { 500.0 },
                        if o.enabled { TEXT } else { SUBTLE },
                    )
                    .grow(1.0)
                    .min_w(0.0)
                    .wrap()
                    .a11y_hidden(),
                )
                .children(
                    (!o.detail.is_empty())
                        .then(|| label(&o.detail, 11.0, 400.0, MUTED).wrap().a11y_hidden()),
                )
                .child(
                    el().w(14.0)
                        .h(16.0)
                        .center()
                        .children(checked.then(|| sk::glyph('\u{f00c}', 11.0, TEXT)))
                        .a11y_hidden(),
                );
            let mut item = ListboxItem::new(o.id, o.title)
                .selected(checked)
                .disabled(!o.enabled)
                .visual(visual);
            if !o.detail.is_empty() {
                item = item.description(o.detail);
            }
            items.push(item);
        }
        let list = Listbox::new(format!("{key}-options"))
            .label(&title)
            .items(items)
            .container(col().w_full().gap(2.0))
            .on_choose(move |s: &mut State, _, id| {
                if s.hub.browser().detail_menu() == Some(menu)
                    && s.hub_admits_detail(epoch, &choose_scope)
                {
                    s.hub.set_detail_menu(None);
                    choose(s, id);
                }
            })
            .build();
        let mut content = col().w_full().gap(5.0).child(list);
        if !actions.is_empty() {
            content = content.child(divider()).child(
                col()
                    .key("runtime-install-actions")
                    .role("group")
                    .label(s.t(tr::hub_runtime_missing()))
                    .w_full()
                    .gap(2.0)
                    .children(actions),
            );
        }
        layer.push(
            col()
                .key(format!("{key}-menu"))
                .role("dialog")
                .label(&title)
                .w(if menu == DetailMenu::Backend {
                    420.0
                } else {
                    width.max(220.0)
                })
                .max_h(280.0)
                .padding(5.0)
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
                        .child(content),
                )
                .focus_return(key)
                .modal(true, move |s: &mut State| {
                    if s.hub.browser().detail_menu() == Some(menu)
                        && s.hub_admits_detail(epoch, &close_scope)
                    {
                        s.hub.set_detail_menu(None);
                    }
                })
                .anchored_fit(key, Side::Bottom, Align::Center, 5.0),
        );
    }
    trigger
}
fn group(key: &str, title: String) -> El {
    col()
        .key(key)
        .w_full()
        .gap(9.0)
        .child(label(title, 15.0, 650.0, TEXT))
}
fn line(title: String, hint: Option<String>, control: El) -> El {
    row()
        .w_full()
        .min_h(34.0)
        .gap(12.0)
        .items_center()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(label(title, 13.0, 500.0, TEXT).wrap())
                .children(hint.map(|h| label(h, 11.0, 400.0, MUTED).wrap())),
        )
        .child(control)
}
fn status(
    s: &State,
    ready: bool,
    yes: neuromita::localization::LocalizedText,
    no: neuromita::localization::LocalizedText,
) -> El {
    row()
        .items_center()
        .gap(6.0)
        .child(
            el().size(6.0, 6.0)
                .radius(3.0)
                .fill(c(if ready { SUCCESS } else { SUBTLE })),
        )
        .child(label(s.t(if ready { yes } else { no }), 12.0, 500.0, MUTED).wrap())
}
fn model_selector(s: &State, p: &Package, m: &Model, layer: &mut Vec<El>) -> El {
    let options = p
        .models
        .iter()
        .map(|model| {
            let mut option = OptionRow::new(&model.id, &model.title);
            option.detail = s.t(if model.readiness.weights_ready {
                tr::hub_installed()
            } else {
                tr::hub_not_installed()
            });
            option
        })
        .collect();
    let update_available = s.hub.update_available(&p.key);
    let install_target =
        (m.recipe_installable() && !update_available && !s.hub.verifying_install(&p.key))
            .then_some(m);
    let select = selector(
        s,
        SelectorSpec {
            menu: DetailMenu::Model,
            key: "hub-model",
            title: s.t(tr::hub_model()),
            current: Some(&m.id),
            options,
            width: 320.0,
        },
        |s, id| s.hub.select_model(id.into()),
        layer,
    );
    row()
        .key("hub-model-section")
        .w_full()
        .items_center()
        .gap(10.0)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(label(s.t(tr::hub_model()), 13.0, 600.0, TEXT))
                .children(
                    (!m.language.is_empty())
                        .then(|| label(language_name(&m.language), 11.0, 500.0, MUTED)),
                ),
        )
        .child(select)
        .children(install_target.map(|target| {
            let key = p.key.clone();
            let model = target.id.clone();
            let scope = s.hub.detail_scope();
            let epoch = s.navigation_epoch();
            primary_enabled(
                "hub-model-install",
                s.t(tr::hub_install()),
                !s.hub.locked() && p.supported,
                |visual| visual.h(34.0),
            )
            .on_press(move |s: &mut State| {
                if s.hub_admits_detail(epoch, &scope) {
                    s.hub_install_selected_model(key.clone(), model.clone());
                }
            })
            .build()
        }))
        .children(
            (!m.readiness.weights_ready && !m.automatic_download).then(|| {
                let reason = s.t(i18n(
                    "rune.package.release-has-no-download-sources",
                    "Релиз не содержит ссылок для загрузки",
                ));
                label(reason, 11.0, 500.0, MUTED).wrap().max_w(160.0)
            }),
        )
}
fn receipt(s: &State, r: &Receipt) -> El {
    let name = match r.service {
        AiService::Tts => "TTS",
        AiService::Asr => "ASR",
        AiService::Embedding => "Embedding",
        AiService::Reranker => "Reranker",
        AiService::VoiceConversion => "RVC",
        _ => "Worker",
    };
    let current = r.clone();
    let scope = s.hub.detail_scope();
    let conversion_scope = scope.clone();
    let epoch = s.navigation_epoch();
    let reload = matches!(r.service, AiService::Embedding | AiService::Reranker);
    let action = if r.selected && !reload {
        row()
            .items_center()
            .gap(6.0)
            .child(sk::glyph('\u{f00c}', 12.0, SUCCESS))
            .child(label(s.t(tr::hub_selected()), 12.0, 500.0, TEXT))
    } else {
        primary_enabled(
            &format!("hub-select-{name}-{}", r.reference.package_id),
            s.t(if r.selected {
                tr::hub_reload()
            } else {
                tr::hub_select()
            }),
            r.selectable && !s.hub.locked(),
            |visual| visual.h(34.0),
        )
        .on_press(move |s: &mut State| {
            s.hub_select_at(epoch, &scope, current.clone());
        })
        .build()
    };
    let mut result = col().w_full().gap(8.0);
    if !matches!(r.service, AiService::Tts | AiService::Asr) {
        result = result.child(line(name.into(), None, action));
    }
    if r.rvc_required {
        result = result.child(
            label(
                if r.rvc_available {
                    s.t(tr::hub_rvc_required())
                } else {
                    format!(
                        "{} {}",
                        s.t(tr::hub_rvc_required()),
                        s.t(tr::hub_not_installed())
                    )
                },
                12.0,
                500.0,
                if r.rvc_available { MUTED } else { DANGER },
            )
            .wrap(),
        );
    } else if r.rvc_available || r.rvc_enabled || s.hub.voice_conversion_enabled(r) {
        let revision = r.reference.package_id.clone();
        let enabled = s.hub.voice_conversion_enabled(r);
        let conversion_receipt = r.clone();
        let title = s.t(tr::hub_rvc_conversion());
        result = result.child(line(
            title.clone(),
            None,
            sk::switch_control(
                &format!("hub-rvc-toggle-{revision}"),
                title,
                enabled,
                !s.hub.locked(),
                move |s| {
                    s.hub_toggle_conversion_at(
                        epoch,
                        &conversion_scope,
                        &conversion_receipt,
                        enabled,
                    )
                },
            ),
        ));
    }
    result
}
fn execution(s: &State, p: &Package, layer: &mut Vec<El>) -> El {
    let options = p
        .backends
        .iter()
        .map(|b| {
            let mut o = OptionRow::new(b.id.as_str(), b.title());
            o.backend = Some(b.id);
            o.enabled = b.available && b.missing.is_none();
            o.install = b.available.then_some(b.missing).flatten();
            if b.missing.is_some() {
                o.detail = s.t(tr::hub_not_installed());
            } else if !b.available {
                o.detail = s.t(tr::hub_not_ready());
            }
            o
        })
        .collect();
    let select = if p.backends.len() == 1 {
        let b = &p.backends[0];
        row()
            .items_center()
            .gap(8.0)
            .h(34.0)
            .child(backend_icon(s, b.id))
            .child(label(b.title(), 13.0, 550.0, TEXT))
    } else {
        selector(
            s,
            SelectorSpec {
                menu: DetailMenu::Backend,
                key: "hub-backend",
                title: s.t(tr::hub_backend()),
                current: s.hub.browser().backend_id().map(|b| b.as_str()),
                options,
                width: 290.0,
            },
            |s, id| {
                let backend = s
                    .hub
                    .package()
                    .and_then(|p| p.backends.iter().find(|b| b.id.as_str() == id))
                    .map(|b| b.id);
                if let Some(backend) = backend {
                    s.hub.choose_backend(backend);
                }
            },
            layer,
        )
    };
    let mut result = group("hub-execution", s.t(tr::hub_execution())).child(line(
        s.t(tr::hub_backend()),
        None,
        select,
    ));
    if let Some(b) = s.hub.backend() {
        if b.gpu {
            let gpu = if !b.available {
                label(s.t(tr::hub_gpu_unavailable()), 12.0, 450.0, DANGER)
                    .wrap()
                    .key("hub-gpu-unavailable")
            } else if b.adapters.is_empty() {
                label(s.t(tr::hub_gpu_unselectable()), 12.0, 450.0, MUTED).wrap()
            } else if b.adapters.len() == 1 {
                label(&b.adapters[0].1, 13.0, 550.0, TEXT)
                    .wrap()
                    .key("hub-gpu-fixed")
            } else {
                selector(
                    s,
                    SelectorSpec {
                        menu: DetailMenu::Gpu,
                        key: "hub-gpu",
                        title: s.t(tr::hub_gpu()),
                        current: s.hub.browser().gpu_id(),
                        options: b
                            .adapters
                            .iter()
                            .map(|(id, name)| OptionRow::new(id, name))
                            .collect(),
                        width: 290.0,
                    },
                    |s, id| s.hub.choose_gpu(id),
                    layer,
                )
            };
            result = result.child(line(s.t(tr::hub_gpu()), None, gpu).key("hub-gpu-section"));
        }
        if let Some(dep) = b.missing {
            let backend = b.id;
            let scope = s.hub.detail_scope();
            let epoch = s.navigation_epoch();
            result = result.child(line(
                s.t(tr::hub_runtime_missing()),
                None,
                primary_enabled(
                    "hub-runtime-install",
                    s.t(tr::hub_install()),
                    !s.hub.locked() && b.available,
                    |visual| visual.h(34.0),
                )
                .on_press(move |s: &mut State| {
                    if s.hub_admits_detail(epoch, &scope) {
                        s.hub.request_backend_install(backend, dep);
                    }
                })
                .build(),
            ));
        } else if !b.available {
            result = result.child(body(s.t(tr::hub_not_ready())).wrap());
        }
    } else {
        result = result.child(body(s.t(tr::hub_no_backend())));
    }
    result
}
fn apply_settings(s: &State) -> El {
    let scope = s.hub.detail_scope();
    let epoch = s.navigation_epoch();
    let enabled = s.hub.can_save() && !s.hub.locked();
    row()
        .key("hub-apply-row")
        .w_full()
        .items_center()
        .justify_end()
        .gap(10.0)
        .children(
            (s.hub.inference_edits().is_err())
                .then(|| label(s.t(tr::hub_invalid_number()), 12.0, 400.0, DANGER).grow(1.0)),
        )
        .children(
            (s.hub.inference_edits().is_ok() && s.hub.conversion_edits().is_err())
                .then(|| label(s.t(tr::hub_not_ready()), 12.0, 400.0, DANGER).grow(1.0)),
        )
        .child(
            primary_enabled(
                "hub-save-execution",
                s.t(tr::hub_apply()),
                enabled,
                |visual| visual.h(34.0),
            )
            .on_press(move |s: &mut State| {
                if s.hub_admits_detail(epoch, &scope) && s.hub.can_save() {
                    s.hub.set_confirmation(Some(Confirm::Execution));
                }
            })
            .build(),
        )
}
fn inference(s: &State, p: &Package, m: &Model, layer: &mut Vec<El>) -> Option<El> {
    let controls = m.voice_controls(p);
    if s.hub.browser().parameters().is_empty() && controls.is_none() {
        return None;
    }
    let mut result = group("hub-inference", s.t(tr::hub_inference()));
    for (&k, edit) in s.hub.browser().parameters() {
        let title = s.t(match k {
            InferenceParameter::Steps => tr::hub_steps(),
            InferenceParameter::Seed => tr::hub_seed(),
            InferenceParameter::TokenLimit => tr::hub_token_limit(),
        });
        let key = k.key();
        let (min, max, _) = k.range();
        let scope = s.hub.detail_scope();
        let epoch = s.navigation_epoch();
        result = result.child(line(
            title.clone(),
            Some(format!("{min} – {max}")),
            field(edit, title)
                .key(format!("hub-param-{key}"))
                .h(34.0)
                .w(116.0)
                .disabled(s.hub.locked())
                .on_edit_opt(rune::edit_access_opt(move |s: &mut State| {
                    s.hub_parameter_edit(epoch, &scope, k)
                })),
        ));
    }
    if let Some(controls) = controls {
        let character = selector(
            s,
            SelectorSpec {
                menu: DetailMenu::Character,
                key: "hub-character",
                title: s.t(tr::hub_character()),
                current: Some(s.hub.browser().voice_character().as_str()),
                options: CharacterId::ALL
                    .into_iter()
                    .filter(|id| id.runtime_profile().voice_enabled)
                    .map(|id| OptionRow::new(id.as_str(), s.t(character_definition(id).name)))
                    .collect(),
                width: 220.0,
            },
            |s, id| {
                if let Some(id) = CharacterId::parse(id) {
                    s.hub.change_voice_character(id);
                }
            },
            layer,
        );
        let speaker = selector(
            s,
            SelectorSpec {
                menu: DetailMenu::Speaker,
                key: "hub-speaker",
                title: s.t(tr::hub_speaker()),
                current: s.hub.browser().voice_speaker(),
                options: controls
                    .speakers()
                    .iter()
                    .map(|v| OptionRow::new(v, v))
                    .collect(),
                width: 220.0,
            },
            |s, id| s.hub.choose_speaker(id),
            layer,
        );
        let pitch_range = controls.pitch_range();
        let range = format!("{} – {}", pitch_range.start(), pitch_range.end());
        let pitch_hint = if s.hub.pitch_conversion_enabled() {
            range
        } else {
            format!(
                "{range} · {} ({})",
                s.t(tr::hub_rvc_conversion()),
                s.t(tr::hub_rvc_off())
            )
        };
        let pitch_scope = s.hub.detail_scope();
        let pitch_epoch = s.navigation_epoch();
        result = result
            .child(line(s.t(tr::hub_character()), None, character))
            .child(line(s.t(tr::hub_speaker()), None, speaker))
            .child(line(
                s.t(tr::hub_pitch()),
                Some(pitch_hint),
                field(s.hub.browser().voice_pitch(), "0".into())
                    .key("hub-pitch")
                    .h(34.0)
                    .w(116.0)
                    .disabled(s.hub.locked())
                    .on_edit_opt(rune::edit_access_opt(move |s: &mut State| {
                        s.hub_pitch_edit(pitch_epoch, &pitch_scope)
                    })),
            ));
    }
    Some(result)
}
fn weights(s: &State, p: &Package, m: &Model) -> El {
    let epoch = s.navigation_epoch();
    let scope = s.hub.detail_scope();
    let review_scope = scope.clone();
    let install_scope = scope.clone();
    let mut result = group("hub-weights-section", s.t(tr::hub_model_resources()));
    if !p.verified {
        let key = p.key.clone();
        return result
            .child(body(format!("{} · {}", s.t(tr::hub_package()), mb(p.bytes))).wrap())
            .child(
                primary(
                    "hub-install-package",
                    s.t(tr::hub_install_package()),
                    std::convert::identity,
                )
                .disabled(s.hub.locked() || !p.supported)
                .on_press(move |s: &mut State| {
                    s.hub_open_recipe_at(epoch, &scope, key.clone());
                })
                .build(),
            );
    }
    if !m.artifacts.is_empty() {
        result = result.child(
            button(
                "hub-show-files",
                s.t(tr::hub_weights_local()),
                std::convert::identity,
            )
            .on_press(move |s: &mut State| {
                if s.hub_detail_current(epoch, &scope) {
                    s.hub.toggle_show_files();
                }
            })
            .build(),
        );
    }
    for (arg, required) in m
        .artifacts
        .iter()
        .filter(|(_, required)| *required || s.hub.browser().show_files())
    {
        let epoch = s.navigation_epoch();
        let scope = s.hub.detail_scope();
        let choose_scope = scope.clone();
        let argument = arg.clone();
        let arg_remove = arg.clone();
        let previous = s.hub.browser().paths().get(arg).cloned();
        let choose_previous = previous.clone();
        let filename = previous
            .as_ref()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        let mut line = row()
            .items_center()
            .gap(8.0)
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(3.0)
                    .child(label(
                        format!(
                            "{arg} · {}",
                            s.t(if *required {
                                tr::hub_required_file()
                            } else {
                                tr::hub_optional_file()
                            })
                        ),
                        12.0,
                        550.0,
                        TEXT,
                    ))
                    .child(label(&filename, 11.0, 400.0, MUTED).truncate()),
            )
            .child(
                button(
                    &format!("hub-file-{arg}"),
                    s.t(tr::hub_choose_file()),
                    std::convert::identity,
                )
                .disabled(s.hub.locked())
                .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                    s.choose_hub_artifact(
                        epoch,
                        choose_scope.clone(),
                        argument.clone(),
                        choose_previous.clone(),
                        tx,
                    )
                })
                .build(),
            );
        if !filename.is_empty() {
            line = line.child(
                button(
                    &format!("hub-remove-{arg}"),
                    s.t(tr::hub_remove_file()),
                    std::convert::identity,
                )
                .disabled(s.hub.locked())
                .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                    s.remove_hub_artifact(epoch, &scope, &arg_remove, previous.as_ref(), tx)
                })
                .build(),
            );
        }
        result = result.child(line);
    }
    if let Some(bytes) = s.hub.browser().review_bytes() {
        result = result.child(label(
            format!("{} · {}", s.t(tr::hub_weights_size()), mb(bytes)),
            13.0,
            550.0,
            TEXT,
        ));
    }
    let can_review = m
        .artifacts
        .iter()
        .all(|(arg, required)| !*required || s.hub.browser().paths().contains_key(arg));
    result.child(
        row()
            .items_center()
            .gap(9.0)
            .child(
                label(
                    s.t(if m.readiness.weights_ready {
                        tr::hub_installed()
                    } else {
                        tr::hub_weights_missing()
                    }),
                    12.0,
                    500.0,
                    MUTED,
                )
                .grow(1.0)
                .wrap(),
            )
            .child(
                sk::button_enabled(
                    "hub-review-weights",
                    s.t(tr::hub_weights_plan()),
                    None,
                    false,
                    !s.hub.locked() && can_review,
                    |visual| visual.h(34.0),
                )
                .on_press(move |s: &mut State| {
                    if s.hub_admits_detail(epoch, &review_scope) {
                        s.hub_review_weights();
                    }
                })
                .build(),
            )
            .child(
                primary_enabled(
                    "hub-install-weights",
                    s.t(tr::hub_weights_install()),
                    !s.hub.locked() && s.hub.reviewed(),
                    |visual| visual.h(34.0),
                )
                .on_press(move |s: &mut State| {
                    if s.hub_admits_detail(epoch, &install_scope) {
                        s.hub_install_weights();
                    }
                })
                .build(),
            ),
    )
}

fn detail_tabs(s: &State) -> El {
    let scope = s.hub.detail_scope();
    let epoch = s.navigation_epoch();
    use rune_kit::headless::{TabActivation, TabItem, Tabs};
    Tabs::new("hub-detail-navigation")
        .label(s.t(tr::hub_resources_tab()))
        .activation(TabActivation::Manual)
        .selected(usize::from(
            s.hub.browser().detail_tab() == DetailTab::Resources,
        ))
        .tablist(
            row()
                .key("hub-detail-tabs")
                .w_full()
                .max_w(820.0)
                .gap(4.0)
                .items_center(),
        )
        .tabs(
            [
                (
                    DetailTab::Parameters,
                    "hub-detail-parameters",
                    s.t(tr::hub_open()),
                ),
                (
                    DetailTab::Resources,
                    "hub-detail-resources",
                    s.t(tr::hub_resources_tab()),
                ),
            ]
            .into_iter()
            .map(|(value, key, title)| {
                let active = s.hub.browser().detail_tab() == value;
                let trigger = row()
                    .key(key)
                    .h(32.0)
                    .px(12.0)
                    .radius(7.0)
                    .center()
                    .focus_ring(2.0, 1.0, c(ACCENT))
                    .fill(c(if active { CONTROL } else { TRANSPARENT }))
                    .hover_fill(c(SETTINGS_BUTTON_HOVER))
                    .child(label(
                        title.clone(),
                        13.0,
                        if active { 650.0 } else { 500.0 },
                        if active { TEXT } else { MUTED },
                    ));
                let item = TabItem::new(key, title).trigger(trigger);
                if active {
                    item.controls("hub-detail-scroll")
                } else {
                    item
                }
            }),
        )
        .on_select(move |s: &mut State, _, key| {
            if s.hub_detail_current(epoch, &scope) && s.hub.browser().confirmation().is_none() {
                s.hub.set_detail_tab(if key == "hub-detail-resources" {
                    DetailTab::Resources
                } else {
                    DetailTab::Parameters
                });
            }
        })
        .build_tablist()
}
pub(super) fn view(s: &State, layer: &mut Vec<El>) -> El {
    let epoch = s.navigation_epoch();
    let back_scope = s.hub.detail_scope();
    let title = s
        .hub
        .browser()
        .selected()
        .map(|key| s.model_catalog().package_title(key).to_owned())
        .unwrap_or_default();
    let version = s
        .hub
        .package()
        .map(|p| format!("v{}", p.version))
        .unwrap_or_default();
    let has_tabs = s
        .hub
        .model()
        .is_some_and(|m| m.artifacts.iter().any(|(_, required)| *required));
    let mut content = col().key("hub-detail-content").w_full().gap(14.0);
    if let Some(p) = s.hub.package() {
        if !p.supported {
            content =
                content.child(label(s.t(tr::hub_not_supported()), 13.0, 600.0, DANGER).wrap());
        }
        if let Some(m) = s.hub.model() {
            content = content
                .child(model_selector(s, p, m, layer))
                .child(divider());
            if s.hub.browser().detail_tab() == DetailTab::Parameters {
                let controls = m
                    .receipts
                    .iter()
                    .filter(|r| {
                        !matches!(r.service, AiService::Tts | AiService::Asr)
                            || r.rvc_required
                            || r.rvc_available
                            || r.rvc_enabled
                    })
                    .collect::<Vec<_>>();
                if !controls.is_empty() {
                    let mut section = group("hub-active-model", s.t(tr::hub_service_selection()));
                    for r in controls {
                        section = section.child(receipt(s, r));
                    }
                    content = content.child(section).child(divider());
                }
                if p.rvc_repair_available() {
                    let key = p.key.clone();
                    let scope = s.hub.detail_scope();
                    content = content
                        .child(line(
                            s.t(tr::hub_rvc_conversion()),
                            Some(s.t(tr::hub_recipe_recommended())),
                            button("hub-repair-rvc", s.t(tr::hub_rvc_repair()), |visual| {
                                visual.h(34.0)
                            })
                            .disabled(s.hub.locked())
                            .on_press(move |s: &mut State| {
                                s.hub_open_recipe_at(epoch, &scope, key.clone());
                            })
                            .build(),
                        ))
                        .child(divider());
                }
                content = content.child(execution(s, p, layer));
                if let Some(v) = inference(s, p, m, layer) {
                    content = content.child(divider()).child(v);
                }
                content = content.child(divider()).child(apply_settings(s));
            } else {
                content = content.child(weights(s, p, m));
                for message in &m.readiness.diagnostics {
                    content = content.child(label(message, 12.0, 450.0, MUTED).wrap());
                }
                if let Some(b) = s.hub.backend() {
                    for error in &b.errors {
                        content = content.child(label(error, 12.0, 400.0, DANGER).wrap());
                    }
                }
            }
        } else {
            content = content.child(body(s.t(tr::hub_no_models())));
        }
    } else if let Some(key) = s.hub.browser().selected() {
        let key = key.clone();
        let scope = s.hub.detail_scope();
        content = content.child(body(s.t(tr::hub_issue())).wrap()).child(
            primary(
                "hub-install-pending",
                s.t(tr::hub_install_package()),
                std::convert::identity,
            )
            .disabled(s.hub.locked())
            .on_press(move |s: &mut State| {
                s.hub_open_recipe_at(epoch, &scope, key.clone());
            })
            .build(),
        );
    }
    col()
        .key("hub-detail")
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .items_center()
        .gap(12.0)
        .child(
            row()
                .w_full()
                .max_w(820.0)
                .items_center()
                .gap(12.0)
                .child(
                    sk::button_enabled(
                        "hub-back",
                        String::new(),
                        Some('\u{f060}'),
                        false,
                        !s.hub.locked(),
                        |visual| visual.label(s.t(tr::hub_back())).w(34.0).h(34.0),
                    )
                    .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                        if s.hub_admits_detail(epoch, &back_scope) {
                            s.hub_close();
                            tx.instant();
                        }
                    })
                    .build(),
                )
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(label(title, 21.0, 700.0, TEXT).truncate())
                        .child(label(version, 11.0, 450.0, MUTED)),
                )
                .children(
                    s.hub
                        .package()
                        .map(|p| status(s, p.verified, tr::hub_worker(), tr::hub_available())),
                ),
        )
        .children(s.hub.browser().selected().map(|key| {
            let refresh_scope = s.hub.detail_scope();
            let mut actions = row()
                .key("hub-detail-actions")
                .w_full()
                .max_w(820.0)
                .gap(8.0)
                .justify_end()
                .child(
                    button(
                        "hub-detail-check-updates",
                        s.t(tr::hub_check_updates()),
                        std::convert::identity,
                    )
                    .disabled(s.hub.locked())
                    .on_press(move |s: &mut State| s.hub_check_updates_at(epoch, &refresh_scope))
                    .build(),
                );
            if s.hub.verifying_install(key) {
                actions = actions.child(super::verification_button(s, "hub-detail-update"));
            } else if s.hub.update_available(key) {
                if let Some(recipe) = s
                    .hub
                    .recipe_for(key)
                    .filter(|r| r.stage != super::RecipeStage::Complete)
                {
                    let target = recipe.key.clone();
                    let scope = s.hub.detail_scope();
                    let binding = s.hub_review_binding();
                    actions = actions.child(
                        button(
                            "hub-detail-update",
                            super::recipe_caption(s, recipe.stage),
                            std::convert::identity,
                        )
                        .on_press(move |s: &mut State| {
                            s.hub_show_recipe_status_at(&scope, binding, &target)
                        })
                        .build(),
                    );
                } else {
                    let key = key.clone();
                    let model = s.hub.model().map(|model| model.id.clone());
                    let scope = s.hub.detail_scope();
                    actions = actions.child(
                        primary(
                            "hub-detail-update",
                            s.t(tr::hub_recipe_update()),
                            std::convert::identity,
                        )
                        .disabled(s.hub.locked())
                        .on_press(move |s: &mut State| {
                            if s.hub_admits_detail(epoch, &scope) {
                                s.hub_update_worker(key.clone(), model.clone());
                            }
                        })
                        .build(),
                    );
                }
            }
            if s.hub.package().is_some_and(|package| package.verified) {
                let key = key.clone();
                if let Some(model) = s.hub.model().filter(|model| !model.receipts.is_empty()) {
                    let model = model.id.clone();
                    let key = key.clone();
                    let scope = s.hub.detail_scope();
                    let epoch = s.navigation_epoch();
                    actions = actions.child(
                        button(
                            "hub-remove-resources",
                            s.t(tr::hub_remove_resources()),
                            std::convert::identity,
                        )
                        .disabled(s.hub.locked())
                        .on_press(move |s: &mut State| {
                            if s.hub_admits_detail(epoch, &scope) {
                                s.hub.set_confirmation(Some(super::Confirm::Remove {
                                    key: key.clone(),
                                    model: Some(model.clone()),
                                }));
                            }
                        })
                        .build(),
                    );
                }
                let scope = s.hub.detail_scope();
                let epoch = s.navigation_epoch();
                actions = actions.child(
                    button(
                        "hub-remove-worker",
                        s.t(tr::hub_remove_worker()),
                        std::convert::identity,
                    )
                    .disabled(s.hub.locked())
                    .on_press(move |s: &mut State| {
                        if s.hub_admits_detail(epoch, &scope) {
                            s.hub.set_confirmation(Some(super::Confirm::Remove {
                                key: key.clone(),
                                model: None,
                            }));
                        }
                    })
                    .build(),
                );
            }
            for binding in s.hub_stop_bindings() {
                let model = &binding.target.model;
                actions = actions.child(
                    button(
                        &format!("hub-stop-{}", model.package_id),
                        s.t(tr::hub_stop_worker()),
                        std::convert::identity,
                    )
                    .disabled(s.hub.locked())
                    .on_press(move |s: &mut State| s.hub_stop_worker_at(&binding))
                    .build(),
                );
            }
            actions
        }))
        .children(
            s.hub
                .model()
                .filter(|m| m.artifacts.iter().any(|(_, required)| *required))
                .map(|_| detail_tabs(s)),
        )
        .child(
            {
                let scroll = col().key("hub-detail-scroll");
                if has_tabs {
                    scroll.role("tabpanel").labelled_by(
                        if s.hub.browser().detail_tab() == DetailTab::Resources {
                            "hub-detail-resources"
                        } else {
                            "hub-detail-parameters"
                        },
                    )
                } else {
                    scroll
                }
            }
            .grow(1.0)
            .min_h(0.0)
            .w_full()
            .scroll(ScrollSpec::default())
            .items_center()
            .child(
                col()
                    .w_full()
                    .max_w(820.0)
                    .min_w(0.0)
                    .padding(18.0)
                    .radius(12.0)
                    .fill(c(super::super::super::theme::SETTINGS_PANEL))
                    .border(1.0, c(super::super::super::theme::SETTINGS_BORDER))
                    .child(content),
            ),
        )
}
