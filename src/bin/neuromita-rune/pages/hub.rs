//! AI Hub is a page in the desktop shell, not a second window.
use super::super::{
    components::{action, button, primary},
    hub_state::{Category, Confirm, RecipeSession, RecipeStage},
    model_catalog::{Card, Key},
    state::State,
    strings as tr,
    theme::*,
};
use crate::desktop_common::contracts::VoiceSetAction;
use neuromita::{
    ai_runtime::{
        native_worker_package::WorkerBackendDependency,
        native_worker_runtime::{CudaRuntimePlan, TENSORRT_LICENSE_URL, TensorRtRuntimePlan},
    },
    presentation::ai_hub_catalog::{SpeechHubResourceState, worker_label},
};
use rune::{Align, El, ScrollSpec, Side, TextEdit, TextStyle, col, el, row, text_input};

mod detail;

fn badge(title: impl Into<String>, color: &str) -> El {
    row()
        .h(24.0)
        .center()
        .px(9.0)
        .radius(7.0)
        .fill(c(CONTROL))
        .border(1.0, c(BORDER))
        .child(
            label(title, 11.0, 650.0, color)
                .align(Align::Center)
                .align_y(Align::Center),
        )
}
fn primary_enabled(
    key: &str,
    title: String,
    enabled: bool,
    decorate: impl FnOnce(El) -> El,
) -> rune_kit::headless::Button {
    if enabled {
        primary(key, title, decorate)
    } else {
        button(key, title, |visual| decorate(visual.opacity(0.55))).disabled(true)
    }
}
fn field(edit: &TextEdit, placeholder: String) -> El {
    text_input(edit, TextStyle::new(13.0, 450.0))
        .single_line()
        .h(38.0)
        .align_y(Align::Center)
        .px(11.0)
        .color(c(TEXT))
        .label(&placeholder)
        .placeholder(placeholder, c(SUBTLE))
        .caret(c(TEXT), c(ACCENT_SOFT))
        .fill(c(CONTROL))
        .radius(9.0)
        .border(1.0, c(BORDER))
        .focus_ring(2.0, 1.0, c(ACCENT_HOVER))
}
fn mb(bytes: u64) -> String {
    format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
}
fn category_icon(key: &str) -> &'static str {
    match key {
        "tts" => "tts",
        "asr" => "asr",
        "core" => "runtime",
        "rag" => "rag",
        "else" => "extension",
        "voices" => "tts",
        _ => "hub",
    }
}
fn description(s: &State, card: &Card) -> String {
    s.t(match card.id.as_str() {
        "f5-tts" => tr::hub_desc_f5(),
        "fish-speech-1.5" => tr::hub_desc_fish(),
        "omnivoice" => tr::hub_desc_omni(),
        "silero-tts" => tr::hub_desc_silero(),
        "gigaam-v3" => tr::hub_desc_gigaam(),
        "whisper" => tr::hub_desc_whisper(),
        "semantic" => tr::hub_desc_semantic(),
        "beat-this" => tr::hub_desc_beat(),
        "rvc-v2" => tr::hub_desc_rvc(),
        _ => tr::hub_runtime_desc(),
    })
}
fn language_name(value: &str) -> &str {
    match value {
        "MULTI" => "Multilingual",
        other => other,
    }
}
fn category_bar(s: &State) -> El {
    let epoch = s.navigation_epoch();
    let scope = s.hub.detail_scope();
    row()
        .key("hub-categories")
        .w_full()
        .h(64.0)
        .padding(6.0)
        .gap(5.0)
        .radius(13.0)
        .fill(c(SIDEBAR))
        .border(1.0, c(BORDER))
        .children(Category::ALL.into_iter().map(|category| {
            let scope = scope.clone();
            let selected = s.hub.browser().category() == category;
            let count = if category == Category::Voices {
                s.model_catalog()
                    .voice_inventory()
                    .as_ref()
                    .and_then(|result| result.as_ref().ok())
                    .map_or(0, |c| {
                        c.installed.len()
                            + c.available
                                .iter()
                                .filter(|v| !c.installed.iter().any(|i| i.identity == v.identity))
                                .count()
                    })
            } else {
                s.model_catalog()
                    .cards()
                    .iter()
                    .filter(|c| category.accepts(&c.category))
                    .count()
            };
            let name = match category {
                Category::Tts => "TTS",
                Category::Asr => "ASR",
                Category::Runtime => "Core",
                Category::Rag => "RAG",
                Category::Other => "Else",
                Category::Voices => "VoiceSet",
            };
            let subtitle = s.t(category.title());
            action(
                &format!("hub-category-{}", category.key()),
                &subtitle,
                |visual| {
                    visual
                        .grow(1.0)
                        .min_w(0.0)
                        .h(50.0)
                        .px(8.0)
                        .gap(7.0)
                        .fill(c(if selected { ACCENT_SOFT } else { TRANSPARENT }))
                        .border(1.0, c(if selected { ACCENT_BORDER } else { TRANSPARENT }))
                        .child(s.assets.icon(
                            category_icon(category.key()),
                            19.0,
                            if selected { ICON } else { MUTED },
                        ))
                        .child(
                            col()
                                .grow(1.0)
                                .min_w(0.0)
                                .gap(2.0)
                                .child(label(name, 14.0, 700.0, TEXT))
                                .child(label(&subtitle, 10.0, 450.0, MUTED).truncate()),
                        )
                        .child(badge(
                            count.to_string(),
                            if selected { TEXT } else { MUTED },
                        ))
                },
            )
            .on_press(move |s: &mut State| {
                if s.hub_catalog_current(epoch, &scope) {
                    s.hub.set_category(category);
                }
            })
            .build()
        }))
}
fn card_view(s: &State, card: &Card) -> El {
    let epoch = s.navigation_epoch();
    let scope = s.hub.detail_scope();
    let id = card.id.clone();
    let key = format!("hub-card-{id}");
    let session = s.hub.recipe().filter(|r| r.key.package_id == card.id);
    let verifying = card
        .key
        .as_ref()
        .is_some_and(|key| s.hub.verifying_install(key));
    let installed = card.status == SpeechHubResourceState::PackageAndAssets;

    let package = card
        .key
        .as_ref()
        .and_then(|k| s.model_catalog().packages().iter().find(|p| &p.key == k));
    let mut backends = Vec::new();
    let mut languages = Vec::new();
    if let Some(p) = package {
        for backend in &p.backends {
            if !backends.contains(&backend.title()) {
                backends.push(backend.title());
            }
        }
        for model in &p.models {
            let lang = language_name(&model.language);
            if !lang.is_empty() && !languages.contains(&lang) {
                languages.push(lang);
            }
        }
    }
    if languages.contains(&"Multilingual") {
        languages.retain(|v| *v == "Multilingual");
    }
    let mut title = row()
        .items_center()
        .gap(8.0)
        .child(label(&card.title, 15.0, 650.0, TEXT).truncate());
    if let Some(version) = card
        .version
        .as_ref()
        .or_else(|| package.map(|p| &p.version))
    {
        title = title.child(label(format!("v{version}"), 11.0, 400.0, SUBTLE));
    }
    if card.update_available && !verifying {
        title = title.child(badge(s.t(tr::hub_recipe_new_release()), ICON));
    }
    let info = col().grow(1.0).min_w(0.0).gap(4.0).child(title).child(
        label(
            if card.issue.is_some() {
                s.t(tr::hub_issue())
            } else {
                description(s, card)
            },
            12.0,
            400.0,
            if card.issue.is_some() { DANGER } else { MUTED },
        )
        .truncate(),
    );
    let metadata = col()
        .w(180.0)
        .min_w(0.0)
        .gap(4.0)
        .child(label(backends.join(" · "), 12.0, 600.0, ICON).truncate())
        .child(label(languages.join(" / "), 12.0, 400.0, MUTED).truncate());
    let mut controls = row()
        .key("hub-card-controls")
        .items_center()
        .gap(6.0)
        .w(220.0)
        .justify_end();
    if let Some(key) = &card.key {
        let active = session.filter(|r| r.stage != RecipeStage::Complete);
        if verifying {
            controls = controls
                .child(verification_button(s, &format!("hub-update-{id}")))
                .child(info_button(s, &format!("hub-open-{id}"), key.clone()));
        } else if let Some(recipe) = active {
            let caption = recipe_caption(s, recipe.stage);
            let k = recipe.key.clone();
            let card_key = key.clone();
            let binding = s.hub_review_binding();
            let recipe_scope = s.hub.detail_scope();
            let is_transfer = recipe.stage.transferring();
            let percent = if is_transfer { recipe_percent(s) } else { None };
            // Use an explicit naming relation to the live caption. No copied accessible
            // string can become stale, and the decorative loader does not name the control.
            let mut trigger = super::super::components::action_visual(&format!("hub-install-{id}"))
                .labelled_by("recipe-caption")
                .w(176.0)
                .h(36.0)
                .px(6.0)
                .border(1.0, c(SETTINGS_FIELD_BORDER))
                .fill(c(if is_transfer {
                    SETTINGS_FIELD
                } else {
                    ACCENT_SOFT
                }));
            if is_transfer {
                trigger = trigger.child(
                    rune_kit::Loader::new()
                        .size(13.0)
                        .color(c(ICON))
                        .build(&super::super::theme::kit())
                        .key("recipe-loader")
                        .a11y_hidden(),
                );
            }
            let stage = if percent.is_some() {
                format!("{caption} ·")
            } else {
                caption
            };
            let caption = row()
                .key("recipe-caption")
                .items_center()
                .gap(3.0)
                .min_w(0.0)
                .child(
                    label(stage, 11.0, 600.0, TEXT)
                        .key("stage")
                        .min_w(0.0)
                        .truncate(),
                )
                .children(percent.map(|p| {
                    label(format!("{p}%"), 11.0, 600.0, TEXT)
                        .key("recipe-card-percent")
                        .live_text_reflow(s.hub.download.percent_text())
                }));
            controls = controls.child(
                rune_kit::headless::Button::new(trigger.child(caption))
                    .on_press(move |s: &mut State| {
                        if s.hub_card_current(epoch, &recipe_scope, &card_key) {
                            s.hub_show_recipe_status_at(&recipe_scope, binding, &k);
                        }
                    })
                    .build(),
            );
            if is_transfer {
                let cancel_key = recipe.key.clone();
                let cancel_epoch = s.navigation_epoch();
                let cancel_ticket = s.hub.pending_ticket();
                controls = controls.child(
                    action(
                        &format!("hub-cancel-{id}"),
                        &s.t(tr::hub_cancel_download()),
                        |visual| {
                            visual
                                .size(36.0, 36.0)
                                .px(0.0)
                                .fill(c(SETTINGS_BUTTON))
                                .border(1.0, c(SETTINGS_BUTTON_BORDER))
                                .hover_fill(c("#542B3D"))
                                .child(super::super::settings_kit::glyph('\u{f00d}', 14.0, DANGER))
                        },
                    )
                    .disabled(recipe.stage == RecipeStage::Cancelling)
                    .on_press(move |s: &mut State| {
                        s.hub_request_cancel_recipe_at(cancel_epoch, &cancel_key, cancel_ticket)
                    })
                    .build(),
                );
            } else {
                let k = key.clone();
                controls = controls.child(info_button(s, &format!("hub-open-{id}"), k));
            }
        } else if s.hub.update_available(key) {
            let old = key.clone();
            let model = package.and_then(|p| p.preferred_model.clone());
            controls = controls.child(
                primary(
                    &format!("hub-update-{id}"),
                    s.t(tr::hub_recipe_update()),
                    |visual| visual.w(176.0).h(36.0),
                )
                .disabled(s.hub.locked())
                .on_press(move |s: &mut State| {
                    if s.hub_card_current(epoch, &scope, &old) {
                        s.hub_update_worker(old.clone(), model.clone());
                    }
                })
                .build(),
            );
            controls = controls.child(info_button(s, &format!("hub-open-{id}"), key.clone()));
        } else if installed {
            let k = key.clone();
            let status = row()
                .w(176.0)
                .h(36.0)
                .center()
                .gap(6.0)
                .child(
                    el().size(22.0, 22.0)
                        .radius(11.0)
                        .fill(c("#203A30"))
                        .center()
                        .child(s.assets.icon("check", 12.0, SUCCESS)),
                )
                .child(label(s.t(tr::hub_installed()), 12.0, 550.0, MUTED).truncate());
            controls = controls.child(status);
            controls = controls.child(
                action(&format!("hub-open-{id}"), &s.t(tr::hub_open()), |visual| {
                    visual
                        .size(36.0, 36.0)
                        .px(0.0)
                        .child(s.assets.icon("settings", 16.0, ICON))
                })
                .disabled(s.hub.locked())
                .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                    if s.hub_card_current(epoch, &scope, &k) && !s.hub.locked() {
                        s.hub_open(k.clone());
                        tx.instant();
                    }
                })
                .build(),
            );
        } else {
            let k = key.clone();
            let prepared = card.status == SpeechHubResourceState::PackageOnly;
            let caption = s.t(if prepared {
                tr::hub_recipe_resources()
            } else {
                tr::hub_install()
            });
            controls = controls.child(
                primary(&format!("hub-install-{id}"), caption, |visual| {
                    visual.w(176.0).h(36.0)
                })
                .disabled(s.hub.locked())
                .on_press(move |s: &mut State| {
                    if s.hub_card_current(epoch, &scope, &k) && !s.hub.locked() {
                        if prepared {
                            s.hub_open_recipe(k.clone());
                        } else {
                            s.hub_start_recipe(k.clone());
                        }
                    }
                })
                .build(),
            );
            controls = controls.child(info_button(s, &format!("hub-open-{id}"), key.clone()));
        }
    } else if let Some(dependency) = card.dependency {
        controls = controls.child(
            primary(
                &format!("hub-install-{}", card.id),
                s.t(if installed {
                    tr::hub_installed()
                } else {
                    tr::hub_install()
                }),
                |visual| visual.w(132.0).h(36.0),
            )
            .disabled(installed || s.hub.locked())
            .on_press(move |s: &mut State| {
                if s.hub_catalog_current(epoch, &scope)
                    && !s.hub.locked()
                    && s.model_catalog().cards().iter().any(|card| {
                        card.dependency == Some(dependency)
                            && card.status != SpeechHubResourceState::PackageAndAssets
                            && s.hub.filter(card)
                    })
                {
                    s.hub.set_confirmation(Some(Confirm::Runtime(dependency)));
                }
            })
            .build(),
        );
    }
    panel().key(key).w_full().h(70.0).padding(10.0).child(
        row()
            .h(48.0)
            .items_center()
            .gap(12.0)
            .child(
                el().size(44.0, 44.0)
                    .radius(10.0)
                    .fill(c(ACCENT_SOFT))
                    .center()
                    .child(s.assets.icon(category_icon(&card.category), 23.0, ICON)),
            )
            .child(info)
            .child(metadata)
            .child(controls),
    )
}
fn info_button(s: &State, id: &str, key: Key) -> El {
    let epoch = s.navigation_epoch();
    let scope = s.hub.detail_scope();
    action(id, &s.t(tr::hub_recipe_info()), |visual| {
        visual
            .size(36.0, 36.0)
            .px(0.0)
            .child(super::super::settings_kit::glyph('\u{f05a}', 16.0, ICON))
    })
    .on_press(move |s: &mut State| {
        if s.hub_card_current(epoch, &scope, &key) {
            s.hub_show_recipe(key.clone());
        }
    })
    .build()
}
fn recipe_percent(s: &State) -> Option<i32> {
    s.hub
        .download
        .as_ref()
        .filter(|(_, p, active)| *active && *p >= 0)
        .map(|(_, p, _)| *p)
}
fn verification_button(s: &State, key: &str) -> El {
    let caption = s.t(tr::hub_verifying_install());
    action(key, &caption, |visual| {
        visual
            .size(176.0, 36.0)
            .px(6.0)
            .gap(6.0)
            .fill(c(SETTINGS_BUTTON))
            .hover_fill(c(SETTINGS_BUTTON))
            .child(
                rune_kit::Loader::new()
                    .size(13.0)
                    .color(c(MUTED))
                    .build(&super::super::theme::kit())
                    .a11y_hidden(),
            )
            .child(label(&caption, 12.0, 550.0, MUTED).truncate())
    })
    .disabled(true)
    .build()
}

fn recipe_caption(s: &State, stage: RecipeStage) -> String {
    s.t(match stage {
        RecipeStage::Preparing => tr::hub_recipe_preparing_short(),
        RecipeStage::Review => tr::hub_recipe_resources(),
        RecipeStage::Discovering => tr::hub_recipe_discover_short(),
        RecipeStage::Installing => tr::hub_recipe_installing(),
        RecipeStage::Cancelling => tr::hub_recipe_cancelling(),
        RecipeStage::Complete => tr::hub_installed(),
        RecipeStage::Failed => tr::hub_recipe_failed(),
        RecipeStage::Cancelled => tr::hub_recipe_cancelled(),
    })
}

fn voice_set_catalog(s: &State) -> El {
    let epoch = s.navigation_epoch();
    let scope = s.hub.detail_scope();
    let mut list = col().w_full().gap(10.0);
    if let Some(Ok(inventory)) = s.model_catalog().voice_inventory() {
        let installed = &inventory.installed;
        for set in installed.iter().chain(
            inventory
                .available
                .iter()
                .filter(|v| !installed.iter().any(|i| i.identity == v.identity)),
        ) {
            let ready = installed.iter().any(|i| i.identity == set.identity);
            let identity = set.identity.clone();
            let set_scope = scope.clone();
            list = list.child(
                panel().w_full().padding(14.0).child(
                    row()
                        .items_center()
                        .gap(10.0)
                        .child(
                            col()
                                .grow(1.0)
                                .gap(4.0)
                                .child(label(&set.name, 16.0, 650.0, TEXT))
                                .child(body(format!("{}, {}", set.locale, set.version))),
                        )
                        .child(if ready {
                            badge(s.t(tr::hub_installed()), SUCCESS)
                        } else {
                            primary_enabled(
                                &format!("hub-voice-set-{}-{}", identity.id, identity.revision),
                                s.t(tr::hub_install()),
                                !s.hub.locked(),
                                std::convert::identity,
                            )
                            .on_press(move |s: &mut State| {
                                s.hub_voice_action_at(
                                    epoch,
                                    &set_scope,
                                    VoiceSetAction::Preview(identity.clone()),
                                )
                            })
                            .build()
                        }),
                ),
            );
        }
        if installed.is_empty() && inventory.available.is_empty() {
            list = list.child(body(s.t(tr::hub_empty_filter())));
        }
        for error in &inventory.issues {
            list = list.child(label(error, 12.0, 500.0, MUTED).wrap());
        }
    } else if let Some(Err(error)) = s.model_catalog().voice_inventory() {
        list = list.child(body(error.clone()).wrap());
    } else if !s.preview {
        list = list.child(
            row()
                .gap(8.0)
                .items_center()
                .child(
                    rune_kit::Loader::new()
                        .size(14.0)
                        .build(&super::super::theme::kit()),
                )
                .child(body(s.t(tr::settings_choices_loading()))),
        );
    }
    let refresh_scope = scope.clone();
    col()
        .grow(1.0)
        .min_h(0.0)
        .gap(12.0)
        .child(category_bar(s))
        .child(
            row()
                .items_center()
                .gap(9.0)
                .child(heading(s.t(tr::hub_voice_sets())).grow(1.0))
                .child(
                    button(
                        "hub-voice-set-refresh",
                        s.t(tr::refresh()),
                        std::convert::identity,
                    )
                    .disabled(s.hub.locked())
                    .on_press(move |s: &mut State| {
                        s.hub_voice_action_at(epoch, &refresh_scope, VoiceSetAction::Refresh)
                    })
                    .build(),
                )
                .child(
                    button(
                        "hub-voice-set-import",
                        s.t(tr::hub_voice_set_import()),
                        std::convert::identity,
                    )
                    .disabled(s.hub.locked())
                    .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                        s.choose_hub_voice_import(epoch, scope.clone(), tx)
                    })
                    .build(),
                ),
        )
        .child(
            col()
                .grow(1.0)
                .min_h(0.0)
                .w_full()
                .scroll(ScrollSpec::default())
                .child(list),
        )
}
fn catalog(s: &State) -> El {
    if s.hub.browser().category() == Category::Voices {
        return voice_set_catalog(s);
    }
    let search_epoch = s.navigation_epoch();
    let search_scope = s.hub.detail_scope();
    let filter_scope = search_scope.clone();
    let mut list = col().key("hub-list").w_full().gap(10.0);
    for card in s
        .model_catalog()
        .cards()
        .iter()
        .filter(|card| s.hub.filter(card))
    {
        list = list.child(card_view(s, card));
    }
    if !s.model_catalog().loaded()
        || !s
            .model_catalog()
            .cards()
            .iter()
            .any(|card| s.hub.filter(card))
    {
        list = list.child(
            panel().w_full().padding(24.0).child(
                body(s.t(if s.model_catalog().loaded() {
                    tr::hub_empty_filter()
                } else {
                    tr::hub_wait()
                }))
                .wrap(),
            ),
        );
    }
    col()
        .grow(1.0)
        .min_h(0.0)
        .gap(13.0)
        .child(category_bar(s))
        .child(
            row()
                .items_center()
                .gap(9.0)
                .child(heading(s.t(s.hub.browser().category().title())).grow(1.0))
                .child(
                    field(s.hub.browser().search(), s.t(tr::hub_search()))
                        .key("hub-search")
                        .w(230.0)
                        .on_edit_opt(rune::edit_access_opt(move |s: &mut State| {
                            s.hub_search_edit(search_epoch, &search_scope)
                        })),
                )
                .child(
                    rune_kit::headless::Checkbox::new(
                        s.hub.browser().installed_only(),
                        super::super::components::action_visual("hub-installed-only")
                            .h(38.0)
                            .fill(c(TRANSPARENT))
                            .border(1.0, c(TRANSPARENT))
                            .child(
                                el().size(17.0, 17.0)
                                    .radius(4.0)
                                    .center()
                                    .fill(c(if s.hub.browser().installed_only() {
                                        ACCENT
                                    } else {
                                        CONTROL
                                    }))
                                    .border(
                                        1.0,
                                        c(if s.hub.browser().installed_only() {
                                            ACCENT_HOVER
                                        } else {
                                            BORDER
                                        }),
                                    )
                                    .children(
                                        s.hub
                                            .browser()
                                            .installed_only()
                                            .then(|| s.assets.icon("check", 12.0, TEXT)),
                                    ),
                            )
                            .child(label(s.t(tr::hub_installed_only()), 12.0, 500.0, TEXT)),
                    )
                    .label(s.t(tr::hub_installed_only()))
                    .disabled(s.hub.locked())
                    .on_toggle(move |s: &mut State| {
                        if s.hub_catalog_current(search_epoch, &filter_scope) && !s.hub.locked() {
                            s.hub.toggle_installed_only();
                        }
                    })
                    .build(),
                ),
        )
        .child(
            col()
                .key("hub-catalog-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(list),
        )
}
fn recipe_progress(s: &State) -> El {
    let progress = recipe_percent(s);
    let summary = if s.hub.download.active() {
        label(s.hub.download.summary().get().as_ref(), 12.0, 500.0, MUTED)
            .live_text_reflow(s.hub.download.summary())
    } else {
        label(s.t(tr::hub_working()), 12.0, 500.0, MUTED)
    };
    col()
        .key("hub-recipe-progress")
        .w_full()
        .gap(8.0)
        .child(
            row()
                .key("summary")
                .items_center()
                .gap(8.0)
                .child(
                    rune_kit::Loader::new()
                        .size(17.0)
                        .color(c(ICON))
                        .build(&super::super::theme::kit())
                        .key("loader"),
                )
                .child(summary.key("hub-recipe-summary").grow(1.0).wrap())
                .children(progress.map(|p| {
                    label(format!("{p}%"), 14.0, 650.0, TEXT)
                        .key("hub-recipe-percent")
                        .live_text_reflow(s.hub.download.percent_text())
                })),
        )
        .child(recipe_progress_bar(s, progress))
}

fn recipe_progress_bar(s: &State, progress: Option<i32>) -> El {
    let kit = super::super::theme::kit();
    let Some(percent) = progress else {
        return rune_kit::Progress::new(None)
            .build(&kit)
            .key("hub-recipe-bar");
    };
    let m = kit
        .metrics
        .progress
        .unwrap_or_else(|| rune_kit::ProgressMetrics::kit(&kit));
    let fraction = s.hub.download.fraction().clone();
    let ink = kit.c.border_active;
    let fill = rune::canvas_with_live(s.hub.download.paint(), move |[w, h], _, shape| {
        let width = w * fraction.get();
        if width > 0.0 {
            shape.rounded_rect([0.0, 0.0, width, h], m.fill_radius, ink)
        } else {
            shape
        }
    })
    .key("fill")
    .w_full()
    .h_full()
    .a11y_hidden();
    let mut track = row()
        .key("track")
        .w_full()
        .h(m.height)
        .radius(999.0)
        .fill(kit.c.surface_base);
    if m.border_width > 0.0 {
        track = track.border(m.border_width, kit.c.border_weak);
    }
    let track = if m.fill_radius < m.height * 0.5 {
        track.clip_rounded(999.0)
    } else {
        track.clip_soft(0.0)
    };
    col()
        .key("hub-recipe-bar")
        .role("progressbar")
        .w_full()
        .gap(4.0)
        .range_value((percent as f64 / 100.0).clamp(0.0, 1.0), 0.0, 1.0)
        .live_range_value(s.hub.download.fraction())
        .child(track.child(fill).a11y_hidden())
}

fn recipe_check(checked: bool) -> El {
    el().size(17.0, 17.0)
        .radius(4.0)
        .center()
        .fill(c(if checked { ACCENT } else { SETTINGS_FIELD }))
        .border(1.0, c(if checked { ACCENT_HOVER } else { MUTED }))
        .children(checked.then(|| super::super::settings_kit::glyph('\u{f00c}', 10.0, TEXT)))
}
fn recipe_review(s: &State, recipe: &RecipeSession, layer: &mut Vec<El>) -> El {
    let Some(selection) = &recipe.selection else {
        return body(s.t(tr::hub_issue()));
    };
    let Some(package) = s
        .model_catalog()
        .packages()
        .iter()
        .find(|p| p.key == recipe.key)
    else {
        return body(s.t(tr::hub_issue()));
    };
    let busy = s.hub.busy();
    let updating = recipe.updating;
    let enabled = !updating
        && !busy
        && package.allows_recipe_model_selection
        && package.models.iter().any(|m| m.recipe_installable());
    let count = selection.model_ids.len();
    let caption = match count {
        0 => s.t(tr::hub_recipe_no_models()),
        1 => package
            .models
            .iter()
            .find(|m| selection.model_ids.contains(&m.id))
            .map(|m| m.title.clone())
            .unwrap_or_default(),
        _ => format!("{}: {count}", s.t(tr::hub_recipe_selected())),
    };
    let key = recipe.key.clone();
    let binding = s.hub_review_binding();
    let trigger = rune_kit::headless::Button::new(
        row()
            .key("hub-recipe-model-trigger")
            .w_full()
            .min_w(0.0)
            .h(34.0)
            .radius(8.0)
            .px(10.0)
            .gap(8.0)
            .items_center()
            .fill(c(SETTINGS_FIELD))
            .border(1.0, c(SETTINGS_FIELD_BORDER))
            .hover_fill(c(SETTINGS_BUTTON_HOVER))
            .child(
                label(&caption, 13.0, 550.0, TEXT)
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate(),
            )
            .child(super::super::settings_kit::glyph('\u{f078}', 10.0, MUTED)),
    )
    .label(caption)
    .expanded(recipe.model_menu)
    .disabled(!enabled)
    .has_popup(rune::HasPopup::Dialog)
    .on_press(move |s: &mut State| {
        if !s.hub_review_current(binding) || s.hub.busy() {
            return;
        }
        if !s
            .hub
            .recipe()
            .is_some_and(|r| r.key == key && r.stage == RecipeStage::Review && !r.updating)
        {
            return;
        }
        if !s.model_catalog().packages().iter().any(|p| {
            p.key == key
                && p.allows_recipe_model_selection
                && p.models.iter().any(|m| m.recipe_installable())
        }) {
            return;
        }
        if s.hub.recipe().is_some_and(|r| r.model_menu) {
            s.hub_finish_recipe_models();
        } else {
            s.hub.open_recipe_model_menu(&key);
        }
    })
    .build();
    if recipe.model_menu {
        let list = col()
            .w_full()
            .gap(2.0)
            .children(package.models.iter().map(|model| {
                let checked = selection.model_ids.contains(&model.id);
                let enabled = !busy && model.recipe_installable();
                let id = model.id.clone();
                rune_kit::headless::Checkbox::new(
                    checked,
                    row()
                        .key(format!("hub-recipe-models-option-{id}"))
                        .w_full()
                        .h(34.0)
                        .gap(8.0)
                        .px(8.0)
                        .items_center()
                        .radius(6.0)
                        .fill(c(if checked { ACCENT_SOFT } else { TRANSPARENT }))
                        .hover_fill(c(SETTINGS_BUTTON_HOVER))
                        .child(
                            label(
                                &model.title,
                                12.0,
                                if checked { 650.0 } else { 500.0 },
                                if checked { TEXT } else { MUTED },
                            )
                            .grow(1.0)
                            .min_w(0.0)
                            .truncate(),
                        )
                        .child(if model.readiness.weights_ready {
                            label(s.t(tr::hub_installed()), 11.0, 500.0, SUCCESS)
                        } else if !model.automatic_download {
                            label(s.t(tr::hub_recipe_manual()), 11.0, 500.0, MUTED)
                        } else {
                            recipe_check(checked)
                        }),
                )
                .label(&model.title)
                .disabled(!enabled)
                .on_toggle(move |s: &mut State| {
                    if s.hub_review_current(binding) {
                        s.hub_toggle_recipe_model(&id);
                    }
                })
                .build()
            }));
        layer.push(
            col()
                .key("hub-recipe-model-menu")
                .role("dialog")
                .label(s.t(tr::hub_models()))
                .w(420.0)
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
                        .child(list),
                )
                .focus_return("hub-recipe-model-trigger")
                .modal(true, move |s: &mut State| {
                    if s.hub_review_current(binding) {
                        s.hub_finish_recipe_models();
                    }
                })
                .anchored_fit("hub-recipe-model-trigger", Side::Bottom, Align::Center, 5.0),
        );
    }
    let mut result = col().w_full().gap(12.0);
    if package.allows_recipe_model_selection {
        result = result.child(
            col()
                .gap(5.0)
                .child(label(s.t(tr::hub_models()), 12.0, 550.0, MUTED))
                .child(trigger),
        );
    }
    if updating {
        result = result.child(body(s.t(tr::hub_update_stops_worker())).wrap());
    } else if matches!(
        selection.package_id.as_str(),
        "silero-tts" | "f5-tts" | "fish-speech-1.5" | "omnivoice"
    ) {
        let title = s.t(if selection.package_id == "silero-tts" {
            tr::hub_recipe_rvc()
        } else {
            tr::hub_recipe_rvc_optional()
        });
        result = if package.rvc_available {
            result.child(
                row()
                    .key("hub-recipe-rvc-installed")
                    .items_center()
                    .gap(8.0)
                    .h(30.0)
                    .child(label("RVC v2", 13.0, 500.0, TEXT).grow(1.0))
                    .child(label(s.t(tr::hub_installed()), 11.0, 500.0, SUCCESS)),
            )
        } else {
            result.child(
                rune_kit::headless::Checkbox::new(
                    selection.include_rvc,
                    row()
                        .key("hub-recipe-rvc")
                        .items_center()
                        .gap(8.0)
                        .h(30.0)
                        .radius(6.0)
                        .hover_fill(c(SETTINGS_BUTTON_HOVER))
                        .child(recipe_check(selection.include_rvc))
                        .child(label(title.clone(), 13.0, 500.0, TEXT).wrap()),
                )
                .label(title)
                .disabled(busy)
                .on_toggle(move |s: &mut State| {
                    if s.hub_review_current(binding) {
                        s.hub_toggle_recipe_rvc();
                    }
                })
                .build(),
            )
        };
    }
    if let Some(plan) = &recipe.plan {
        if updating
            && plan
                .entries
                .iter()
                .flat_map(|entry| &entry.models)
                .any(|model| model.bytes > 0)
        {
            result = result.child(body(s.t(tr::hub_update_weights())).wrap());
        }
        let line = |title: String, size: String, installed: bool| {
            row()
                .w_full()
                .min_h(23.0)
                .items_center()
                .gap(8.0)
                .child(label(title, 12.0, 500.0, TEXT).grow(1.0).wrap())
                .child(label(
                    if installed {
                        s.t(tr::hub_installed())
                    } else {
                        size
                    },
                    11.0,
                    450.0,
                    MUTED,
                ))
        };
        result = result.child(divider());
        for entry in &plan.entries {
            let title = format!(
                "{} {}",
                worker_label(&entry.package.package_id).0,
                entry.package.package_version
            );
            let mut branch = col().w_full().gap(3.0).child(line(
                title,
                if entry.archive_cached {
                    s.t(tr::hub_recipe_cached())
                } else {
                    mb(entry.package.archive.size_bytes)
                },
                entry.installed,
            ));
            for model in &entry.models {
                branch = branch.child(
                    row()
                        .px(14.0)
                        .gap(8.0)
                        .items_center()
                        .child(el().w(9.0).h(1.0).fill(c(BORDER)))
                        .child(
                            line(model.title.clone(), mb(model.bytes), model.installed).grow(1.0),
                        ),
                );
            }
            result = result.child(branch);
        }
        if let Some(package) = &plan.pending_rvc {
            result = result.child(
                col()
                    .w_full()
                    .gap(3.0)
                    .child(line("RVC v2".into(), mb(package.archive.size_bytes), false))
                    .child(label(s.t(tr::hub_recipe_discover_hint()), 11.0, 400.0, MUTED).wrap()),
            );
        }
        for runtime in &plan.runtimes {
            result = result.child(line(
                format!("{:?} {}", runtime.dependency, runtime.version),
                mb(runtime.bytes),
                runtime.installed,
            ));
        }
        result = result.child(divider()).child(
            row()
                .items_center()
                .child(label(s.t(tr::hub_weights_size()), 12.0, 500.0, MUTED).grow(1.0))
                .child(label(
                    format!(
                        "{}{}",
                        mb(plan.download_bytes()),
                        if plan.pending_rvc.is_some() { "+" } else { "" }
                    ),
                    15.0,
                    650.0,
                    TEXT,
                )),
        );
    } else if busy {
        result = result.child(recipe_progress(s));
    } else if let Some(error) = &recipe.error {
        result = result.child(label(error, 12.0, 500.0, DANGER).wrap());
    }
    result
}
fn danger_button(
    key: &str,
    title: String,
    filled: bool,
    decorate: impl FnOnce(El) -> El,
) -> rune_kit::headless::Button {
    let visual = super::super::components::action_visual(key)
        .label(&title)
        .fill(c(if filled { "#713345" } else { TRANSPARENT }))
        .border(1.0, c(TRANSPARENT))
        .hover_fill(c("#542B3D"))
        .child(
            label(title, 13.0, 600.0, if filled { TEXT } else { DANGER })
                .align(Align::Center)
                .align_y(Align::Center),
        );
    rune_kit::headless::Button::new(decorate(visual))
}
fn recipe_dialog(s: &State, key: &Key, layer: &mut Vec<El>) -> El {
    let binding = s.hub_review_binding();
    let modal_epoch = s.navigation_epoch();
    let modal_revision = s.hub.browser().presentation_revision();
    let recipe = s.hub.recipe_for(key);
    let stage = recipe.map(|r| r.stage);
    let card = s
        .model_catalog()
        .cards()
        .iter()
        .find(|card| card.key.as_ref() == Some(key));
    let title = card
        .map(|c| c.title.clone())
        .unwrap_or_else(|| worker_label(&key.package_id).0.into());
    let heading_text = stage
        .map(|stage| recipe_caption(s, stage))
        .unwrap_or_else(|| s.t(tr::hub_recipe_info()));
    let mut content = col().w_full().gap(12.0);
    match (stage, recipe) {
        (None, _) => {
            content = content
                .child(
                    body(
                        card.map(|card| description(s, card))
                            .unwrap_or_else(|| worker_label(&key.package_id).1.into()),
                    )
                    .wrap()
                    .key("recipe-description"),
                )
                .child(
                    body(s.t(tr::hub_recipe_info_hint()))
                        .wrap()
                        .key("recipe-info-hint"),
                );
            if let Some(card) = card {
                let details = [
                    card.version.as_ref().map(|v| format!("v{v}")),
                    card.bytes.map(mb),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ");
                if !details.is_empty() {
                    content =
                        content.child(label(details, 13.0, 550.0, MUTED).key("recipe-details"));
                }
            }
        }
        (Some(RecipeStage::Review), Some(recipe)) => {
            content = content.child(recipe_review(s, recipe, layer).key("recipe-review"));
        }
        (Some(RecipeStage::Complete), _) => {
            content = content.child(
                col()
                    .key("recipe-complete")
                    .w_full()
                    .items_center()
                    .py(14.0)
                    .gap(12.0)
                    .child(
                        el().size(64.0, 64.0)
                            .radius(32.0)
                            .fill(c("#203A30"))
                            .center()
                            .child(s.assets.icon("check", 30.0, SUCCESS)),
                    )
                    .child(label(s.t(tr::hub_installed()), 21.0, 650.0, TEXT).align(Align::Center)),
            );
            if let Some(warning) = recipe.and_then(|r| r.error.as_ref()) {
                content = content.child(body(warning).wrap().key("recipe-warning"));
            }
        }
        (Some(RecipeStage::Failed | RecipeStage::Cancelled), Some(recipe)) => {
            content = content.child(
                label(
                    heading_text.clone(),
                    18.0,
                    650.0,
                    if stage == Some(RecipeStage::Failed) {
                        DANGER
                    } else {
                        MUTED
                    },
                )
                .key("recipe-failure-heading"),
            );
            if let Some(error) = &recipe.error {
                content = content.child(body(error).wrap().key("recipe-error"));
            }
            content = content.child(
                body(s.t(tr::hub_recipe_resume_hint()))
                    .wrap()
                    .key("recipe-resume-hint"),
            );
        }
        (Some(_), _) => {
            content = content
                .child(
                    label(heading_text.clone(), 15.0, 600.0, TEXT).key("recipe-progress-heading"),
                )
                .child(recipe_progress(s).key("recipe-progress-content"))
                .child(
                    label(s.t(tr::hub_recipe_background_hint()), 12.0, 400.0, MUTED)
                        .wrap()
                        .key("recipe-background-hint"),
                );
        }
    }
    let trt = recipe
        .and_then(|r| r.plan.as_ref())
        .is_some_and(|plan| plan.requires_license())
        && stage == Some(RecipeStage::Review);
    if trt {
        content = content.child(
            button(
                "hub-runtime-license",
                s.t(tr::hub_license()),
                std::convert::identity,
            )
            .on_press(|_: &mut State, tx: &mut rune::Tx| {
                let _ = tx.open_url(TENSORRT_LICENSE_URL);
            })
            .build(),
        );
    }
    let mut footer = row().justify_end().items_center().gap(8.0);
    if stage != Some(RecipeStage::Review) {
        footer = footer.child(
            super::super::settings_kit::button(
                "hub-confirm-cancel",
                s.t(tr::hub_recipe_close()),
                None,
                false,
                std::convert::identity,
            )
            .on_press(move |s: &mut State| {
                s.hub_cancel_confirmation_at(modal_epoch, modal_revision)
            })
            .build(),
        );
    }
    if stage.is_some_and(RecipeStage::transferring) {
        footer = footer.child(
            danger_button(
                "hub-recipe-cancel-operation",
                s.t(tr::hub_recipe_cancel_action()),
                false,
                std::convert::identity,
            )
            .disabled(stage == Some(RecipeStage::Cancelling))
            .on_press(move |s: &mut State| {
                if s.hub_review_current(binding) {
                    s.hub_request_cancel_recipe();
                }
            })
            .build(),
        );
    } else if stage == Some(RecipeStage::Review) {
        let can_confirm = !s.hub.busy()
            && recipe.is_some_and(|r| {
                !r.model_menu
                    && r.plan
                        .as_ref()
                        .is_none_or(|plan| plan.has_installation_targets())
            });
        if s.model_catalog()
            .packages()
            .iter()
            .find(|p| &p.key == key)
            .is_some_and(|p| {
                p.models
                    .iter()
                    .any(|m| m.artifacts.iter().any(|(_, required)| *required))
            })
        {
            let key = key.clone();
            footer = footer.child(
                button(
                    "hub-recipe-manual",
                    s.t(tr::hub_recipe_manual()),
                    std::convert::identity,
                )
                .disabled(s.hub.busy())
                .on_press(move |s: &mut State| {
                    if s.hub_review_current(binding) {
                        s.hub_defer_recipe();
                        s.hub_open(key.clone());
                    }
                })
                .build(),
            );
        }
        footer = footer.child(
            super::super::settings_kit::button(
                "hub-recipe-defer",
                s.t(tr::hub_recipe_later()),
                None,
                false,
                std::convert::identity,
            )
            .disabled(s.hub.busy())
            .on_press(move |s: &mut State| {
                if s.hub_review_current(binding) {
                    s.hub_defer_recipe();
                }
            })
            .build(),
        );
        let text = if recipe
            .and_then(|r| r.plan.as_ref())
            .is_some_and(|p| p.pending_rvc.is_some())
        {
            tr::hub_recipe_discover()
        } else if recipe.is_some_and(|r| r.plan.is_none()) {
            tr::hub_recipe_retry()
        } else if trt {
            tr::hub_accept_install()
        } else {
            tr::hub_recipe_install_selected()
        };
        footer = footer.child(
            super::super::settings_kit::button_enabled(
                "hub-confirm-accept",
                s.t(text),
                None,
                true,
                can_confirm,
                std::convert::identity,
            )
            .on_press(move |s: &mut State| s.hub_review_confirm(binding))
            .build(),
        );
    } else if stage != Some(RecipeStage::Complete) {
        footer = footer.child(
            super::super::settings_kit::button_enabled(
                "hub-confirm-accept",
                s.t(tr::hub_install()),
                None,
                true,
                !s.hub.busy() && !s.hub.recipe_reserved(),
                std::convert::identity,
            )
            .on_press(move |s: &mut State| s.hub_review_confirm(binding))
            .build(),
        );
    }
    let subtitle = if stage == Some(RecipeStage::Review) {
        format!("{} · {}", title, s.t(tr::hub_confirm_install()))
    } else {
        title
    };
    panel()
        .key("hub-confirmation")
        .w_full()
        .padding(20.0)
        .gap(14.0)
        .shadow(8.0, 24.0, c("#00000066"))
        .child(
            row()
                .items_center()
                .gap(9.0)
                .child(label(subtitle, 19.0, 650.0, TEXT).grow(1.0).truncate())
                .child(
                    action("hub-recipe-close", &s.t(tr::hub_recipe_close()), |visual| {
                        visual
                            .size(28.0, 28.0)
                            .px(0.0)
                            .fill(c(TRANSPARENT))
                            .border(1.0, c(TRANSPARENT))
                            .child(super::super::settings_kit::glyph('\u{f00d}', 12.0, MUTED))
                    })
                    .on_press(move |s: &mut State| {
                        s.hub_cancel_confirmation_at(modal_epoch, modal_revision)
                    })
                    .build(),
                ),
        )
        .child(
            col()
                .w_full()
                .shrink()
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(content),
        )
        .child(footer)
}
fn confirm(s: &State, confirm: &Confirm, layer: &mut Vec<El>) -> El {
    let modal_epoch = s.navigation_epoch();
    let modal_revision = s.hub.browser().presentation_revision();
    let (title, details) = match confirm {
        Confirm::Package(key) => return recipe_dialog(s, key, layer),
        Confirm::Remove { model, .. } => {
            let (title, warning) = if model.is_some() {
                (
                    tr::hub_remove_resources(),
                    tr::hub_remove_resources_warning(),
                )
            } else {
                (tr::hub_remove_worker(), tr::hub_remove_worker_warning())
            };
            let title = s.t(title);
            return panel()
                .key("hub-confirmation")
                .w_full()
                .padding(20.0)
                .gap(12.0)
                .child(label(title.clone(), 19.0, 650.0, TEXT))
                .child(body(s.t(warning)).wrap())
                .child(
                    row()
                        .justify_end()
                        .gap(8.0)
                        .child(
                            button(
                                "hub-remove-cancel",
                                s.t(tr::hub_cancel()),
                                std::convert::identity,
                            )
                            .on_press(move |s: &mut State| {
                                s.hub_cancel_confirmation_at(modal_epoch, modal_revision)
                            })
                            .build(),
                        )
                        .child(
                            danger_button(
                                "hub-remove-confirm",
                                title,
                                true,
                                std::convert::identity,
                            )
                            .on_press(move |s: &mut State| {
                                s.hub_confirm_at(modal_epoch, modal_revision)
                            })
                            .build(),
                        ),
                );
        }
        Confirm::CancelRecipe { key, ticket, .. } => {
            let binding = s.hub_review_binding();
            let active = s.hub_can_cancel_recipe(key, *ticket);
            return panel()
                .key("hub-confirmation")
                .w_full()
                .padding(20.0)
                .gap(12.0)
                .child(label(
                    s.t(tr::hub_recipe_cancel_question()),
                    19.0,
                    650.0,
                    TEXT,
                ))
                .child(body(s.t(tr::hub_recipe_cancel_warning())).wrap())
                .child(
                    row()
                        .justify_end()
                        .gap(8.0)
                        .child(
                            button(
                                "hub-cancel-keep",
                                s.t(tr::hub_recipe_keep()),
                                std::convert::identity,
                            )
                            .on_press(move |s: &mut State| {
                                s.hub_cancel_confirmation_at(modal_epoch, modal_revision)
                            })
                            .build(),
                        )
                        .child(
                            danger_button(
                                "hub-cancel-confirm",
                                s.t(tr::hub_recipe_cancel_action()),
                                true,
                                std::convert::identity,
                            )
                            .disabled(!active)
                            .on_press(move |s: &mut State| s.hub_review_confirm(binding))
                            .build(),
                        ),
                );
        }
        Confirm::VoiceSet(plan) => {
            let name = s
                .model_catalog()
                .voice_inventory()
                .as_ref()
                .and_then(|inventory| inventory.as_ref().ok())
                .and_then(|inventory| {
                    inventory
                        .available
                        .iter()
                        .chain(&inventory.installed)
                        .find(|set| set.identity == plan.identity)
                })
                .map_or(plan.identity.id.as_str(), |set| set.name.as_str());
            (
                s.t(tr::hub_voice_sets()),
                format!(
                    "{} · {}\n{}: {} / {}",
                    name,
                    mb(plan.download_bytes),
                    s.t(tr::hub_installed()),
                    plan.installed_files.len(),
                    plan.installed_files.len() + plan.missing_files.len()
                ),
            )
        }
        Confirm::Runtime(dep) => (
            s.t(tr::hub_confirm_runtime()),
            match dep {
                WorkerBackendDependency::CudaRuntime => format!(
                    "CUDA Runtime · {}",
                    mb(CudaRuntimePlan::download_size_bytes())
                ),
                WorkerBackendDependency::TensorRtRtx => format!(
                    "TensorRT-RTX · {}",
                    mb(TensorRtRuntimePlan::download_size_bytes())
                ),
            },
        ),
        Confirm::Execution => (s.t(tr::hub_confirm_execution()), String::new()),
        Confirm::Discard => (s.t(tr::hub_discard()), String::new()),
        Confirm::Model(id) => (s.t(tr::hub_unsaved()), id.clone()),
        Confirm::Character(id) => (s.t(tr::hub_unsaved()), id.to_string()),
    };
    let trt = matches!(
        confirm,
        Confirm::Runtime(WorkerBackendDependency::TensorRtRtx)
    );
    let mut result = panel()
        .key("hub-confirmation")
        .w_full()
        .padding(14.0)
        .gap(9.0)
        .border(1.0, c(ACCENT_BORDER))
        .child(label(title, 14.0, 650.0, TEXT).wrap())
        .child(body(details).wrap());
    if trt {
        result = result.child(
            button(
                "hub-runtime-license",
                s.t(tr::hub_license()),
                std::convert::identity,
            )
            .on_press(|_: &mut State, tx: &mut rune::Tx| {
                let _ = tx.open_url(TENSORRT_LICENSE_URL);
            })
            .build(),
        );
    }
    result.child(
        row()
            .justify_end()
            .gap(9.0)
            .child(
                button(
                    "hub-confirm-cancel",
                    s.t(tr::hub_cancel()),
                    std::convert::identity,
                )
                .on_press(move |s: &mut State| {
                    s.hub_cancel_confirmation_at(modal_epoch, modal_revision)
                })
                .build(),
            )
            .child(
                primary_enabled(
                    "hub-confirm-accept",
                    s.t(if trt {
                        tr::hub_accept_install()
                    } else {
                        tr::hub_confirm()
                    }),
                    true,
                    std::convert::identity,
                )
                .on_press(move |s: &mut State| s.hub_confirm_at(modal_epoch, modal_revision))
                .build(),
            ),
    )
}
fn passive_feedback(s: &State) -> El {
    let error = s.hub.error.clone();
    let messages: Vec<_> = [
        error.clone(),
        s.hub.notice.as_ref().map(|notice| s.t(notice.clone())),
        (s.hub.pending_kind().is_some() && !s.hub.recipe_reserved())
            .then(|| s.t(tr::hub_working())),
    ]
    .into_iter()
    .flatten()
    .collect();
    let color = if error.is_some() {
        DANGER
    } else if s.hub.notice.is_some() {
        SUCCESS
    } else {
        MUTED
    };
    super::super::settings_kit::operation_feedback(
        "hub-operation-feedback",
        (!messages.is_empty()).then(|| (messages.join(" • "), color)),
    )
}

fn transfer_bar(s: &State, percent: i32) -> El {
    let fraction = s.hub.download.fraction().clone();
    let bar = rune::canvas_with_live(s.hub.download.paint(), move |[w, h], _, shape| {
        let width = w * fraction.get();
        if width > 0.0 {
            shape.rounded_rect([0.0, 0.0, width, h], 3.0, c(ACCENT))
        } else {
            shape
        }
    })
    .key("hub-transfer-bar")
    .w_full()
    .h(5.0)
    .radius(3.0)
    .fill(c(CONTROL));
    if percent >= 0 {
        bar.role("progressbar")
            .range_value((percent as f64 / 100.0).clamp(0.0, 1.0), 0.0, 1.0)
            .live_range_value(s.hub.download.fraction())
    } else {
        bar.a11y_hidden()
    }
}

fn operation_status(s: &State) -> Option<El> {
    let active_recipe = s.hub.recipe().filter(|recipe| {
        let in_catalog = s.hub.browser().selected().is_none()
            && s.model_catalog()
                .cards()
                .iter()
                .any(|card| card.key.as_ref() == Some(&recipe.key) && s.hub.filter(card));
        let selected_install = recipe.requested_model.is_some()
            && s.hub.browser().selected() == Some(&recipe.key)
            && s.hub.browser().model_id() == recipe.requested_model.as_deref();
        !in_catalog && (!recipe.stage.terminal() || selected_install)
    });
    let download = s
        .hub
        .download
        .as_ref()
        .filter(|(_, _, active)| *active && !s.hub.recipe_reserved());
    if download.is_none() && active_recipe.is_none() {
        return None;
    }
    let mut status = col().key("hub-operation-status").w_full().gap(6.0);
    if let Some((summary, percent, _)) = download {
        let cancel_target = s.hub.download.cancel_target();
        let epoch = s.navigation_epoch();
        status = status.child(
            panel()
                .padding(11.0)
                .gap(6.0)
                .child(
                    row()
                        .items_center()
                        .gap(9.0)
                        .child(
                            label(summary, 12.0, 550.0, TEXT)
                                .key("hub-transfer-summary")
                                .grow(1.0)
                                .wrap()
                                .live_text_reflow(s.hub.download.summary()),
                        )
                        .child(
                            label(format!("{percent}%"), 12.0, 650.0, TEXT)
                                .key("hub-transfer-percent")
                                .live_text_reflow(s.hub.download.percent_text()),
                        )
                        .child(
                            button(
                                "hub-cancel-download",
                                s.t(tr::hub_cancel_download()),
                                std::convert::identity,
                            )
                            .disabled(
                                cancel_target.is_none() || s.hub.browser().confirmation().is_some(),
                            )
                            .on_press(move |s: &mut State| {
                                if let Some(operation) = cancel_target {
                                    s.hub_cancel_download_at(epoch, operation);
                                }
                            })
                            .build(),
                        ),
                )
                .child(transfer_bar(s, *percent)),
        );
    }
    if let Some(recipe) = active_recipe {
        let key = recipe.key.clone();
        let cancel_key = key.clone();
        let status_scope = s.hub.detail_scope();
        let status_binding = s.hub_review_binding();
        let cancel_epoch = s.navigation_epoch();
        let cancel_ticket = s.hub.pending_ticket();
        let transferring = recipe.stage.transferring();
        let progress = transferring.then(|| recipe_percent(s)).flatten();
        let caption = format!(
            "{} — {}",
            worker_label(&key.package_id).0,
            recipe_caption(s, recipe.stage)
        );
        status = status.child(
            panel()
                .padding(9.0)
                .gap(6.0)
                .child(
                    row()
                        .items_center()
                        .gap(9.0)
                        .children(transferring.then(|| {
                            rune_kit::Loader::new()
                                .size(16.0)
                                .build(&super::super::theme::kit())
                        }))
                        .child(label(caption, 13.0, 600.0, TEXT).grow(1.0).truncate())
                        .children(progress.map(|percent| {
                            label(format!("{percent}%"), 12.0, 650.0, TEXT)
                                .key("hub-session-percent")
                                .live_text_reflow(s.hub.download.percent_text())
                        }))
                        .child(
                            button(
                                "hub-session-open",
                                s.t(tr::hub_recipe_info()),
                                std::convert::identity,
                            )
                            .on_press(move |s: &mut State| {
                                s.hub_show_recipe_status_at(&status_scope, status_binding, &key)
                            })
                            .build(),
                        )
                        .children(transferring.then(|| {
                            danger_button(
                                "hub-session-cancel",
                                s.t(tr::hub_recipe_cancel_action()),
                                false,
                                std::convert::identity,
                            )
                            .disabled(recipe.stage == RecipeStage::Cancelling)
                            .on_press(move |s: &mut State| {
                                s.hub_request_cancel_recipe_at(
                                    cancel_epoch,
                                    &cancel_key,
                                    cancel_ticket,
                                )
                            })
                            .build()
                        })),
                )
                .children(
                    recipe
                        .error
                        .as_ref()
                        .map(|message| label(message, 12.0, 500.0, DANGER).wrap()),
                ),
        );
    }
    Some(status)
}

pub fn view(s: &State) -> El {
    let epoch = s.navigation_epoch();
    let scope = s.hub.detail_scope();
    let page = col()
        .key("page-hub")
        .w_full()
        .h_full()
        .padding(24.0)
        .gap(12.0)
        .fill(c(BACKGROUND))
        .children(s.hub.browser().selected().is_none().then(|| {
            row()
                .key("hub-header")
                .items_center()
                .gap(12.0)
                .child(
                    el().size(44.0, 44.0)
                        .radius(11.0)
                        .fill(c(ACCENT_SOFT))
                        .border(1.0, c(ACCENT_BORDER))
                        .center()
                        .child(s.assets.icon("hub", 24.0, ICON)),
                )
                .child(
                    col()
                        .grow(1.0)
                        .gap(3.0)
                        .child(label("AI Hub", 24.0, 750.0, TEXT))
                        .child(body(s.t(tr::hub_subtitle())).wrap()),
                )
                .child(if s.preview {
                    badge(s.t(tr::hub_preview_data()), SUBTLE)
                } else {
                    badge(
                        format!(
                            "{} {}",
                            s.t(tr::hub_model_count()),
                            s.model_catalog().cards().len()
                        ),
                        MUTED,
                    )
                })
                .child(
                    button("hub-refresh", s.t(tr::hub_check_updates()), |visual| {
                        visual.h(38.0)
                    })
                    .disabled(s.hub.locked())
                    .on_press(move |s: &mut State| s.hub_check_updates_at(epoch, &scope))
                    .build(),
                )
        }))
        .children(s.hub.browser().selected().is_none().then(divider))
        .child(passive_feedback(s));
    let mut layer = Vec::new();
    let content = page
        .child(if s.hub.browser().selected().is_some() {
            detail::view(s, &mut layer)
        } else {
            catalog(s)
        })
        .children(operation_status(s).map(|status| {
            if s.hub.browser().selected().is_some() {
                row().w_full().justify_center().child(status.max_w(820.0))
            } else {
                status
            }
        }));
    if let Some(confirmation) = s.hub.browser().confirmation() {
        let modal_epoch = s.navigation_epoch();
        let modal_revision = s.hub.browser().presentation_revision();
        let mut popups = Vec::new();
        let panel = confirm(s, confirmation, &mut popups)
            .role("dialog")
            .label(s.t(tr::hub_confirm_install()))
            .max_w(
                if matches!(
                    confirmation,
                    Confirm::Package(_) | Confirm::CancelRecipe { .. }
                ) {
                    510.0
                } else {
                    720.0
                },
            )
            .min_h(0.0)
            .shrink()
            .modal(false, move |s: &mut State| {
                s.hub_cancel_confirmation_at(modal_epoch, modal_revision)
            });
        layer.push(
            el().key("hub-confirm-scrim")
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .fill(super::super::settings_kit::form_kit().c.scrim)
                .a11y_hidden(),
        );
        layer.push(
            col()
                .key("hub-confirm-layer")
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .padding(16.0)
                .center()
                .child(panel),
        );
        layer.extend(popups);
    }
    rune_kit::root(content, layer)
}
