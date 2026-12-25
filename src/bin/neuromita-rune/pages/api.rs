//! PyQt API workspace (two panes, 9pt splitter, fixed toolbar and independent editor tabs).
use super::super::{
    api_state::{Field, Flag, PresetCardRead, PresetMenuAction, ProviderIntent, Target},
    settings_kit as sk,
    state::State,
    strings as tr,
    theme::*,
};
use neuromita::{
    generation::PresetId,
    presentation::{PresetsPresenter, ProviderOption},
};
use rune::{El, ScrollSpec, TextStyle, col, el, row, text_input};
use rune_kit::{Menu, MenuItem, TextInput, headless::Button};

fn editable(s: &State) -> bool {
    !s.api_workspace_read().busy && s.api_workspace_read().selected.is_some()
}
fn live(s: &State) -> bool {
    s.api_workspace_read().live
}
fn input(s: &State, f: Field, key: &str, title: &str, hint: String, enabled: bool) -> El {
    let nav = s.navigation_epoch();
    let draft = s.api_workspace_read().draft_epoch;
    if f != Field::Key {
        return sk::line_edit_opt_changed(
            s.api_workspace_read().field(f),
            key,
            title,
            hint,
            enabled,
            move |s: &mut State| s.api_field_edit(nav, draft, f),
            move |s: &mut State, _| {
                if f == Field::Model {
                    s.api_model_changed_at(nav, draft);
                }
            },
        );
    }
    let revealed = s.api_workspace_read().key.is_revealed();
    let edit = sk::secret_line(
        s.api_workspace_read().key,
        key,
        title,
        hint,
        enabled,
        sk::SecretFieldGeometry::Api,
        move |s: &mut State| s.api_secret_at(nav, draft),
    );
    row()
        .w_full()
        .items_center()
        .gap(6.0)
        .child(col().grow(1.0).min_w(0.0).child(edit))
        .child(
            Button::new(
                el().key("api-key-eye")
                    .size(30.0, 40.0)
                    .center()
                    .radius(5.0)
                    .hover_fill(c(SETTINGS_BUTTON_HOVER))
                    .child(sk::glyph(
                        if revealed { '\u{f070}' } else { '\u{f06e}' },
                        16.0,
                        MUTED,
                    )),
            )
            .label(s.t(tr::api_toggle_key()))
            .disabled(!enabled)
            .on_press(move |s: &mut State| s.api_reveal_at(nav, draft, revealed))
            .build(),
        )
}
fn link(s: &State, title: String, url: &'static str) -> El {
    let enabled = url.starts_with("https://");
    let scope = s.api_action_scope();
    label(
        title.clone(),
        12.0,
        400.0,
        if enabled { ACCENT_HOVER } else { MUTED },
    )
    .role("link")
    .label(title)
    .focusable(enabled)
    .disabled(!enabled)
    .on_press(move |s: &mut State, tx: &mut rune::Tx| {
        s.api_provider_link_at(scope, url, tx);
    })
}
fn field(
    s: &State,
    f: Field,
    key: &str,
    title: String,
    hint: String,
    help: Option<El>,
    enabled: bool,
) -> El {
    col()
        .grow(1.0)
        .min_w(0.0)
        .gap(6.0)
        .child(
            row()
                .w_full()
                .items_center()
                .gap(6.0)
                .child(
                    label(
                        title.clone(),
                        12.0,
                        400.0,
                        if s.api_workspace_read().field_dirty(f) {
                            ACCENT_HOVER
                        } else {
                            TEXT
                        },
                    )
                    .wrap(),
                )
                .child(spacer())
                .children(help),
        )
        .child(input(s, f, key, &title, hint, enabled))
}
fn badge(text: String, bg: &str, fg: &str, padding: f32) -> El {
    el().h(14.0)
        .px(padding)
        .radius(3.0)
        .fill(c(bg))
        .center()
        .child(label(text, 9.0, 700.0, fg))
}
fn provider_item(s: &State, p: Option<&ProviderOption>, name: &str) -> El {
    let mut item = row()
        .min_w(0.0)
        .gap(6.0)
        .items_center()
        .child(
            s.assets
                .provider(p.map(|p| p.icon).unwrap_or(""), 20.0)
                .mr(4.0),
        )
        .child(label(name, 12.0, 400.0, TEXT).truncate());
    if let Some(p) = p {
        match p.badge_kind {
            "local" => {
                item = item.child(badge(
                    "LOCAL".into(),
                    PROVIDER_LOCAL,
                    PROVIDER_LOCAL_TEXT,
                    5.0,
                ))
            }
            "ru" => item = item.child(badge("RU".into(), PROVIDER_RU, "#FFFFFF", 5.0)),
            "subscription" => {
                item = item.child(badge(s.t(tr::api_subscription()), ACCENT, "#FFFFFF", 4.0))
            }
            _ => {}
        }
        if p.badge_kind != "local" {
            if matches!(p.pricing, "free" | "mixed") {
                item = item.child(badge("FREE".into(), PROVIDER_FREE, "#FFFFFF", 4.0));
            }
            if matches!(p.pricing, "paid" | "mixed") {
                item = item.child(sk::glyph('\u{f155}', 12.0, PROVIDER_PAID));
            }
        }
    }
    item
}
fn template(s: &State, layer: &mut Vec<El>) -> El {
    use rune_kit::headless::SelectOption;
    let provider = s.api_workspace_read().provider;
    let title = s.t(tr::api_template());
    let name = provider
        .map(|p| p.name.to_owned())
        .unwrap_or_else(|| s.t(tr::api_no_template()));
    let open = s.api_workspace_read().provider_open;
    let trigger = row()
        .h(40.0)
        .w_full()
        .min_w(0.0)
        .radius(7.0)
        .border(1.0, c(SETTINGS_BORDER))
        .fill(c(SETTINGS_FIELD))
        .px(12.0)
        .gap(10.0)
        .items_center()
        .child(
            s.assets
                .provider(provider.map(|p| p.icon).unwrap_or(""), 18.0),
        )
        .child(label(name.clone(), 12.0, 400.0, TEXT).truncate().grow(1.0))
        .child(sk::glyph(
            if open { '\u{f077}' } else { '\u{f078}' },
            12.0,
            ACCENT,
        ));
    let none = s.t(tr::api_no_template());
    let mut options = vec![SelectOption::new("none", none.clone())];
    let mut visuals = std::collections::BTreeMap::new();
    if open {
        visuals.insert("none", provider_item(s, None, &none));
    }
    {
        for p in s.api_workspace_read().providers {
            options.push(SelectOption::new(p.id, p.name).disabled(!p.supported));
            if open {
                visuals.insert(p.id, provider_item(s, Some(p), p.name));
            }
        }
    }
    let current = if s.api_workspace_read().template.is_empty() {
        "none"
    } else {
        s.api_workspace_read().template
    };
    let nav = s.navigation_epoch();
    let draft = s.api_workspace_read().draft_epoch;
    let popup = s.api_workspace_read().provider_epoch;
    let kit = sk::form_kit();
    let select = sk::form_select(
        "api-provider",
        trigger,
        title.clone(),
        Some(current),
        options,
        editable(s),
        310.0,
    )
    .current_label(Some(name))
    .surface(
        kit.elevate(
            col()
                .min_w(310.0)
                .max_w(600.0)
                .min_h(0.0)
                .radius(kit.radius.md)
                .fill(c(SETTINGS_PANEL))
                .border(1.0, kit.c.border_base),
            &kit.elevation.floating,
        ),
    )
    .rows_container(col().key("rows").items_stretch())
    .render_option(move |opt| {
        let item = row()
            .h(32.0)
            .px(12.0)
            .items_center()
            .fill(c(if opt.selected {
                ACCENT_SOFT
            } else {
                SETTINGS_PANEL
            }))
            .child(
                visuals
                    .get(opt.id)
                    .expect("provider option visual")
                    .clone()
                    .a11y_hidden(),
            );
        if opt.disabled {
            item.layer_opacity(0.5)
        } else {
            item.focus_highlight(c(ACCENT_SOFT))
        }
    })
    .open(open)
    .on_toggle(move |s: &mut State| {
        s.api_provider_intent(nav, draft, popup, ProviderIntent::Toggle)
    })
    .on_close(move |s: &mut State| s.api_provider_intent(nav, draft, popup, ProviderIntent::Close))
    .on_choose(move |s: &mut State, id, _| {
        s.api_provider_intent(nav, draft, popup, ProviderIntent::Choose(id))
    });
    col()
        .grow(1.0)
        .min_w(0.0)
        .gap(6.0)
        .child(
            row()
                .w_full()
                .items_center()
                .gap(6.0)
                .child(label(title, 12.0, 400.0, TEXT).wrap())
                .child(spacer())
                .children(
                    provider
                        .filter(|p| !p.documentation.is_empty())
                        .map(|p| link(s, s.t(tr::api_documentation()), p.documentation)),
                ),
        )
        .child(select.build(layer))
}
fn preset_card(
    s: &State,
    p: PresetCardRead<'_>,
    index: usize,
    total: usize,
    active: Option<PresetId>,
    layer: &mut Vec<El>,
) -> El {
    let id = p.id;
    let scope = s.api_action_scope();
    let current = s.api_workspace_read().selected == Some(id);
    let Some((revision, vision)) = s.api_workspace_read().vision_route() else {
        return el();
    };
    let is_vision = vision == Some(id);
    let route_title = if is_vision {
        s.t(tr::api_vision_direct())
    } else {
        s.t(tr::api_vision_assign())
    };
    let mut name = row()
        .w_full()
        .items_center()
        .gap(6.0)
        .child(label(p.name.to_owned(), 14.0, 700.0, TEXT).truncate());
    if is_vision {
        name = name
            .child(label("Vision", 11.0, 700.0, ACCENT_HOVER).key(format!("api-vision-{}", id.0)));
    }
    if active == Some(id) {
        name = name.child(
            el().key(format!("api-active-dot-{}", id.0))
                .size(9.0, 9.0)
                .radius(4.5)
                .fill(c(SUCCESS)),
        );
    }
    if current && s.api_workspace_read().dirty() {
        name = name.child(label("•", 14.0, 700.0, ACCENT_HOVER));
    }
    let icon = p.icon;
    let actions = Menu::new(format!("api-actions-{}", id.0))
        .trigger(
            Button::new(
                el().size(24.0, 30.0)
                    .radius(6.0)
                    .center()
                    .hover_fill(c(SETTINGS_BUTTON_HOVER))
                    .child(sk::glyph('\u{f142}', 15.0, MUTED)),
            )
            .label(s.t(tr::api_actions()))
            .disabled(s.api_workspace_read().busy)
            .on_press(move |s: &mut State| s.api_open_menu(scope, id))
            .build(),
        )
        .min_width(300.0)
        .open(s.api_workspace_read().menu() == Some(id))
        .on_close(move |s: &mut State| s.api_close_menu(scope, id))
        .item(
            MenuItem::new(s.t(tr::api_use()))
                .disabled(!live(s) || !p.configured || active == Some(id))
                .on_select(move |s: &mut State| {
                    s.api_menu_choose(scope, id, PresetMenuAction::Activate)
                }),
        )
        .item(
            MenuItem::new(route_title)
                .disabled(!live(s) || !p.configured || s.api_workspace_read().dirty())
                .on_select(move |s: &mut State| {
                    s.api_menu_choose(scope, id, PresetMenuAction::Vision(revision))
                }),
        )
        .item(
            MenuItem::new(s.t(tr::api_move_up()))
                .disabled(!live(s) || index == 0)
                .on_select(move |s: &mut State| {
                    s.api_menu_choose(scope, id, PresetMenuAction::Move(-1))
                }),
        )
        .item(
            MenuItem::new(s.t(tr::api_move_down()))
                .disabled(!live(s) || index + 1 == total)
                .on_select(move |s: &mut State| {
                    s.api_menu_choose(scope, id, PresetMenuAction::Move(1))
                }),
        )
        .item(
            MenuItem::new(s.t(tr::api_delete()))
                .danger(true)
                .disabled(!live(s) || is_vision || (current && s.api_workspace_read().dirty()))
                .on_select(move |s: &mut State| {
                    s.api_menu_choose(scope, id, PresetMenuAction::RequestDelete)
                }),
        )
        .build(&sk::form_kit(), layer);
    row()
        .key(format!("api-preset-{}", id.0))
        .w_full()
        .h(56.0)
        .radius(10.0)
        .border(1.0, c(if current { ACCENT } else { SETTINGS_BORDER }))
        .fill(c(if current {
            SETTINGS_HEADING_BG
        } else {
            SETTINGS_FIELD
        }))
        .px(12.0)
        .gap(10.0)
        .items_center()
        .hover_fill(c(SETTINGS_BUTTON_HOVER))
        .child(
            Button::new(
                row()
                    .key(format!("api-select-{}", id.0))
                    .grow(1.0)
                    .min_w(0.0)
                    .h_full()
                    .gap(10.0)
                    .items_center()
                    .child(s.assets.provider(icon, 26.0))
                    .child(
                        col().grow(1.0).min_w(0.0).gap(2.0).child(name).child(
                            label(
                                if p.model.is_empty() {
                                    s.t(tr::api_not_configured())
                                } else {
                                    p.model.to_owned()
                                },
                                12.0,
                                400.0,
                                MUTED,
                            )
                            .truncate(),
                        ),
                    ),
            )
            .label(p.name)
            .disabled(s.api_workspace_read().busy)
            .on_press(move |s: &mut State| {
                if s.api_action_current(scope) {
                    s.api_request_target(Target::Select(id));
                }
            })
            .build(),
        )
        .child(actions)
}
fn sidebar(s: &State, layer: &mut Vec<El>) -> El {
    let scope = s.api_action_scope();
    let query = s.api_workspace_read().search.text.trim().to_lowercase();
    let active = s.api_workspace_read().active;
    let mut cards = col().w_full().gap(6.0);
    if s.api_workspace_read().catalog_present {
        let mut count = 0;
        let read = s.api_workspace_read();
        let total = read.preset_cards().len();
        for (i, p) in read.preset_cards().enumerate() {
            if query.is_empty()
                || [p.name, p.model, p.endpoint]
                    .into_iter()
                    .any(|v| v.to_lowercase().contains(&query))
                || p.provider.to_lowercase().contains(&query)
            {
                count += 1;
                cards = cards.child(preset_card(s, p, i, total, active, layer));
            }
        }
        if count == 0 {
            cards = cards.child(
                col()
                    .w_full()
                    .center()
                    .py(28.0)
                    .gap(8.0)
                    .child(sk::hint(s.t(if query.is_empty() {
                        tr::api_empty()
                    } else {
                        tr::api_no_matches()
                    })))
                    .children(
                        query
                            .is_empty()
                            .then(|| sk::hint(s.t(tr::api_empty_hint()))),
                    ),
            );
        }
    } else {
        cards = cards.child(sk::hint(s.t(tr::settings_waiting())));
    }
    let search = TextInput::new(s.api_workspace_read().search)
        .label(s.t(tr::api_search()))
        .placeholder(s.t(tr::api_search()))
        .width(None)
        .height(40.0)
        .text_style(TextStyle::new(12.0, 400.0))
        .leading_icon(&rune_kit::glyphs::SEARCH)
        .on_edit_opt(move |s: &mut State| s.api_search_at(scope))
        .build(&sk::form_kit())
        .key("api-search");
    col()
        .key("api-sidebar")
        .w_full()
        .h_full()
        .min_h(0.0)
        .radius(12.0)
        .border(1.0, c(SETTINGS_BORDER))
        .fill(c(SETTINGS_PANEL))
        .px(10.0)
        .pt(14.0)
        .pb(10.0)
        .gap(10.0)
        .child(
            row()
                .w_full()
                .h(40.0)
                .items_center()
                .gap(10.0)
                .child(col().grow(1.0).min_w(0.0).child(search))
                .child(
                    sk::button_enabled(
                        "api-add",
                        s.t(tr::api_add()),
                        None,
                        true,
                        live(s),
                        |visual| visual.h(40.0),
                    )
                    .on_press(move |s: &mut State| {
                        if s.api_action_current(scope) {
                            s.api_request_target(Target::Create);
                        }
                    })
                    .build(),
                ),
        )
        .child(
            col()
                .key("api-list-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(cards),
        )
}
fn header(s: &State, wide: bool) -> El {
    let scope = s.api_action_scope();
    let nav = s.navigation_epoch();
    let provider = s.api_workspace_read().provider;
    let active = s
        .api_workspace_read()
        .selected
        .is_some_and(|id| s.api_workspace_read().active == Some(id));
    let dirty = s.api_workspace_read().dirty();
    let title = &s.api_workspace_read().field(Field::Name).text;
    let mut name = row().w_full().min_w(0.0).gap(6.0).items_center().child(
        label(
            if title.is_empty() {
                s.t(tr::api_new())
            } else {
                title.clone()
            },
            18.0,
            700.0,
            TEXT,
        )
        .truncate()
        .shrink()
        .min_w(0.0),
    );
    if active {
        name = name.child(
            el().key("api-active-tag")
                .radius(9.0)
                .h(24.0)
                .px(9.0)
                .center()
                .fill(c(SETTINGS_BUTTON))
                .border(1.0, c(SETTINGS_BORDER))
                .child(label(s.t(tr::api_active()), 11.0, 600.0, SUCCESS)),
        );
    }
    let identity = row()
        .grow(1.0)
        .min_w(0.0)
        .gap(12.0)
        .items_center()
        .child(
            s.assets
                .provider(provider.map(|p| p.icon).unwrap_or(""), 38.0),
        )
        .child(
            col().grow(1.0).min_w(0.0).gap(2.0).child(name).child(
                label(
                    provider
                        .map(|p| p.name.to_owned())
                        .unwrap_or_else(|| s.t(tr::api_provider_missing())),
                    12.0,
                    400.0,
                    MUTED,
                )
                .truncate(),
            ),
        );
    let mut actions = row().gap(12.0).items_center().child(
        if let Some(ticket) = s.api_workspace_read().checking() {
            sk::button(
                "api-check-cancel",
                s.t(tr::api_check_cancel()),
                None,
                false,
                |visual| visual.h(40.0),
            )
            .on_press(move |s: &mut State| s.api_cancel_check_at(nav, ticket))
            .build()
        } else {
            sk::button_enabled(
                "api-check",
                s.t(tr::api_check()),
                Some('\u{f0c1}'),
                false,
                live(s) && s.api_workspace_read().can_check(),
                |visual| visual.h(40.0),
            )
            .on_press(move |s: &mut State| {
                if s.api_action_current(scope) {
                    s.api_check();
                }
            })
            .build()
        },
    );
    if dirty {
        actions = actions.child(
            sk::button_enabled(
                "api-cancel",
                s.t(tr::api_cancel_edit()),
                Some('\u{f2ea}'),
                false,
                editable(s),
                |visual| visual.h(40.0),
            )
            .on_press(move |s: &mut State| s.api_discard_at(scope))
            .build(),
        );
    }
    actions = actions.child(
        sk::button_enabled(
            "api-save",
            s.t(tr::api_save()),
            Some('\u{f0c7}'),
            dirty,
            live(s) && dirty && s.api_workspace_read().can_save(),
            |visual| visual.h(40.0),
        )
        .on_press(move |s: &mut State| {
            if s.api_action_current(scope) {
                s.api_save();
            }
        })
        .build(),
    );
    let compact = !wide;
    let h = if compact {
        col()
            .gap(8.0)
            .py(10.0)
            .child(identity.w_full())
            .child(row().w_full().justify_end().child(actions))
    } else {
        row()
            .h(69.0)
            .gap(12.0)
            .items_center()
            .child(identity)
            .child(actions)
    };
    h.key("api-editor-header")
        .w_full()
        .radius(10.0)
        .fill(c(SETTINGS_FIELD))
        .border(1.0, c(SETTINGS_BORDER))
        .px(18.0)
}
fn tabs(s: &State) -> El {
    let scope = s.api_action_scope();
    use rune_kit::headless::{TabActivation, TabItem, Tabs};
    Tabs::new("api-editor-navigation")
        .label(s.t(tr::settings_tab_api()))
        .activation(TabActivation::Manual)
        .selected(usize::from(s.api_workspace_read().generation))
        .tablist(
            row()
                .key("api-editor-tabs")
                .h(46.0)
                .w_full()
                .corners([11.0, 11.0, 0.0, 0.0])
                .clip_corners([11.0, 11.0, 0.0, 0.0])
                .fill(c(SETTINGS_FIELD))
                .items_center(),
        )
        .tabs(
            [
                (
                    false,
                    s.t(tr::api_connection()),
                    '\u{f0c1}',
                    "api-tab-connection",
                    "api-connection-scroll",
                ),
                (
                    true,
                    s.t(tr::api_generation()),
                    '\u{f1de}',
                    "api-tab-generation",
                    "api-generation-scroll",
                ),
            ]
            .into_iter()
            .map(|(generation, title, icon, key, panel)| {
                let selected = s.api_workspace_read().generation == generation;
                let trigger = row()
                    .key(key)
                    .h(46.0)
                    .px(22.0)
                    .gap(9.0)
                    .corners(if generation {
                        [0.0; 4]
                    } else {
                        [11.0, 0.0, 0.0, 0.0]
                    })
                    .items_center()
                    .focus_ring(2.0, 1.0, c(ACCENT))
                    .fill(c(if selected {
                        SETTINGS_BUTTON
                    } else {
                        TRANSPARENT
                    }))
                    .hover_fill(c(SETTINGS_BUTTON_HOVER))
                    .child(sk::glyph(icon, 14.0, MUTED))
                    .child(label(
                        title.clone(),
                        12.0,
                        600.0,
                        if selected { TEXT } else { MUTED },
                    ))
                    .child(
                        el().pin(Some(0.0), None, Some(0.0), Some(0.0))
                            .h(2.0)
                            .fill(c(if selected { ACCENT } else { TRANSPARENT })),
                    );
                let item = TabItem::new(key, title).trigger(trigger);
                if selected { item.controls(panel) } else { item }
            }),
        )
        .on_select(move |s: &mut State, _, key| match key {
            "api-tab-generation" => s.api_select_editor_tab(scope, true),
            "api-tab-connection" => s.api_select_editor_tab(scope, false),
            _ => {}
        })
        .build_tablist()
}
fn endpoint_segment(s: &State, field: Field, key: &str, enabled: bool) -> El {
    let edit = s.api_workspace_read().field(field);
    let scheme = field == Field::Scheme;
    let nav = s.navigation_epoch();
    let draft = s.api_workspace_read().draft_epoch;
    let mut e = text_input(edit, TextStyle::new(12.0, 400.0).lh(18.0))
        .key(key)
        .label(if scheme { "HTTPS" } else { "Server address" })
        .single_line()
        .h(24.0)
        .align_y(rune::Align::Center)
        .px(1.0)
        .color(c(if enabled { TEXT } else { MUTED }))
        .caret(c(TEXT), c(ACCENT_SOFT))
        .border_sides(
            [0.0, 0.0, 1.0, 0.0],
            c(if edit.focused {
                ACCENT
            } else {
                SETTINGS_FIELD_BORDER
            }),
        )
        .focusable(enabled)
        .disabled(!enabled)
        .on_edit_opt(move |s: &mut State| s.api_field_edit(nav, draft, field))
        .on_input_paste(move |s: &mut State, content, tx| {
            s.api_endpoint_paste_at(nav, draft, content.text().trim(), tx)
        })
        .on_input_key(move |s: &mut State, event, tx| {
            s.api_endpoint_key_at(nav, draft, field, event, tx)
        });
    if !scheme {
        e = e
            .w_fit()
            .min_w(22.0)
            .max_w(360.0)
            .shrink()
            .placeholder("127.0.0.1:1234", c(MUTED))
            .animate_edit_layout();
    } else {
        e = e.w(12.0).align(rune::Align::Center);
    }
    e = e
        .on_input_change(move |s: &mut State, tx| s.api_endpoint_changed_at(nav, draft, field, tx));
    e
}
fn endpoint(s: &State, enabled: bool) -> El {
    let title = s.t(tr::api_url());
    let value =
        if let Some(path) = PresetsPresenter::local_request_path(s.api_workspace_read().template) {
            row()
                .key("api-url")
                .w_full()
                .min_w(0.0)
                .h(40.0)
                .px(11.0)
                .items_center()
                .radius(10.0)
                .fill(c(SETTINGS_FIELD))
                .border(1.0, c(SETTINGS_BORDER))
                .child(label("http", 12.0, 400.0, SUBTLE))
                .child(endpoint_segment(
                    s,
                    Field::Scheme,
                    "api-url-scheme",
                    enabled,
                ))
                .child(label("://", 12.0, 400.0, SUBTLE))
                .child(endpoint_segment(
                    s,
                    Field::Endpoint,
                    "api-url-address",
                    enabled,
                ))
                .child(label(path, 12.0, 400.0, SUBTLE))
                .child(spacer())
        } else if PresetsPresenter::endpoint_editable(s.api_workspace_read().template) {
            input(
                s,
                Field::Endpoint,
                "api-url",
                &title,
                s.t(tr::api_url_placeholder()),
                enabled,
            )
        } else {
            sk::read_only_field(
                "api-url",
                &title,
                s.api_workspace_read().display_url(),
                false,
            )
        };
    col()
        .w_full()
        .gap(6.0)
        .child(label(
            title,
            12.0,
            400.0,
            if s.api_workspace_read().field_dirty(Field::Endpoint)
                || s.api_workspace_read().field_dirty(Field::Scheme)
            {
                ACCENT_HOVER
            } else {
                TEXT
            },
        ))
        .child(value)
}
fn connection(s: &State, layer: &mut Vec<El>) -> El {
    let nav = s.navigation_epoch();
    let draft = s.api_workspace_read().draft_epoch;
    let provider = s.api_workspace_read().provider;
    let enabled = editable(s);
    let configured = !s.api_workspace_read().template.is_empty();
    let mut body = col()
        .key("api-connection-content")
        .w_full()
        .padding(20.0)
        .gap(16.0)
        .child(
            row()
                .w_full()
                .gap(16.0)
                .items_start()
                .child(field(
                    s,
                    Field::Name,
                    "api-name",
                    s.t(tr::api_name()),
                    s.t(tr::api_name()),
                    None,
                    enabled,
                ))
                .child(template(s, layer)),
        )
        .child(endpoint(s, enabled));
    body = body.child(
        row()
            .w_full()
            .gap(16.0)
            .items_start()
            .child(field(
                s,
                Field::Model,
                "api-model",
                s.t(tr::api_model()),
                s.t(tr::api_model_placeholder()),
                provider
                    .filter(|p| !p.models_url.is_empty())
                    .map(|p| link(s, s.t(tr::api_models_link()), p.models_url)),
                enabled && configured,
            ))
            .child(field(
                s,
                Field::Key,
                "api-key",
                s.t(tr::api_key()),
                s.t(tr::api_key_placeholder()),
                provider
                    .filter(|p| !p.credentials_url.is_empty())
                    .map(|p| link(s, s.t(tr::api_key_link()), p.credentials_url)),
                enabled && configured,
            )),
    );
    if s.api_workspace_read().credential_error && !s.api_workspace_read().field_dirty(Field::Key) {
        body = body.child(sk::hint(s.t(tr::api_credential_unavailable())));
    }
    body = body
        .child(super::super::api_resilience::reserve_section(
            s,
            enabled && configured,
        ))
        .child(sk::collapsible(
            s,
            "api-advanced",
            s.t(tr::api_advanced()),
            Some(s.t(tr::api_advanced_note())),
            '\u{f1de}',
            false,
            col()
                .w_full()
                .gap(10.0)
                .child(sk::value_row(
                    s.t(tr::api_request_format()),
                    provider.map(|p| p.schema_label).unwrap_or("—").into(),
                ))
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .items_center()
                        .child(
                            sk::hint(format!(
                                "{}: {}",
                                s.t(tr::pipeline_summary()),
                                s.api_workspace_read().pipeline_count
                            ))
                            .grow(1.0),
                        )
                        .children(
                            PresetsPresenter::pipeline_editable(s.api_workspace_read().template)
                                .then(|| {
                                    sk::button_enabled(
                                        "api-pipeline",
                                        s.t(tr::api_pipeline()),
                                        Some('\u{f1de}'),
                                        false,
                                        enabled,
                                        std::convert::identity,
                                    )
                                    .on_press(move |s: &mut State| {
                                        s.api_pipeline_open_at(nav, draft)
                                    })
                                    .build()
                                }),
                        ),
                ),
        ))
        .children(
            (s.api_workspace_read().template == "openrouter")
                .then(|| super::super::api_routing::view(s, enabled, layer)),
        )
        .child(super::super::api_resilience::fallback_section(
            s,
            enabled && configured,
            layer,
        ));
    body
}
fn checkbox(s: &State, key: String, flag: Flag, enabled: bool) -> El {
    let on = s.api_workspace_read().flag(flag);
    let nav = s.navigation_epoch();
    let draft = s.api_workspace_read().draft_epoch;
    let visual = el()
        .key(key)
        .size(18.0, 18.0)
        .radius(4.0)
        .center()
        .fill(c(if on { ACCENT } else { SETTINGS_FIELD }))
        .border(1.0, c(if on { ACCENT } else { SETTINGS_FIELD_BORDER }))
        .opacity(if enabled { 1.0 } else { 0.55 })
        .children(on.then(|| sk::glyph('\u{f00c}', 11.0, TEXT)));
    rune_kit::headless::Checkbox::new(on, visual)
        .label(s.t(tr::api_send_parameter()))
        .disabled(!enabled)
        .on_toggle(move |s: &mut State| s.api_flag_at(nav, draft, flag, on))
        .build()
}
fn generation(s: &State, wide: bool, layer: &mut Vec<El>) -> El {
    let provider = s.api_workspace_read().provider;
    let schema = provider.map(|p| p.schema_label).unwrap_or("—");
    let enabled = editable(s) && provider.is_some();
    let mut toolbar = super::super::api_parameters::toolbar(s, enabled);
    let format = sk::hint(format!("{}{schema}", s.t(tr::api_format())));
    if wide {
        toolbar = row()
            .gap(10.0)
            .items_center()
            .child(col().grow(1.0).min_w(0.0).child(format))
            .child(toolbar);
    } else {
        toolbar = col().w_full().gap(8.0).child(format).child(toolbar);
    }
    let mut content = col()
        .key("api-generation-content")
        .w_full()
        .padding(16.0)
        .gap(14.0)
        .child(toolbar)
        .child(sk::hint(s.t(tr::api_params_note())));
    let read = s.api_workspace_read();
    if !read.catalog_present {
        return content;
    }
    let mut rows = super::super::api_parameters::form(s, enabled, layer);
    for p in read
        .parameters
        .iter()
        .filter(|p| matches!(p.id, "stream" | "timeout" | "max_retries"))
    {
        let title = s.t(p.title.clone());
        let key = format!("api-param-{}", p.id);
        let field_control = match p.id {
            "stream" => row()
                .key(key)
                .w_full()
                .h(40.0)
                .items_center()
                .gap(8.0)
                .child(checkbox(
                    s,
                    "api-stream-value".into(),
                    Flag::Stream,
                    enabled,
                ))
                .child(label(s.t(tr::settings_on()), 12.0, 400.0, TEXT)),
            _ => input(
                s,
                if p.id == "timeout" {
                    Field::Timeout
                } else {
                    Field::Retries
                },
                &key,
                &title,
                p.default_value.into(),
                enabled,
            ),
        };
        let hint = if p.id == "max_retries" {
            s.t(neuromita::localization::i18n("rune.help.retries", "Повторы после первого запроса. Значение 2 даёт три попытки. В разделе «Модели → Настройки генерации» можно задать общее число попыток для каждого пресета."))
        } else {
            s.t(p.description.clone())
        };
        rows = rows.child(
            row()
                .help(hint)
                .key(format!("api-parameter-{}", p.id))
                .w_full()
                .min_h(60.0)
                .py(10.0)
                .gap(16.0)
                .items_center()
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(4.0)
                        .child(sk::ink(title).wrap())
                        .child(sk::hint(s.t(p.description.clone()))),
                )
                .child(col().w(180.0).child(field_control)),
        );
    }
    content = content.child(rows);
    content
}
fn delete_consent(s: &State, scope: super::super::api_state::ApiActionScope, id: PresetId) -> El {
    let checked = s.api_workspace_read().delete_checked();
    let title = s.t(tr::api_deletion_consent());
    let mark = el()
        .size(18.0, 18.0)
        .radius(4.0)
        .center()
        .fill(c(if checked { ACCENT } else { SETTINGS_FIELD }))
        .border(1.0, c(SETTINGS_FIELD_BORDER))
        .children(checked.then(|| sk::glyph('\u{f00c}', 11.0, TEXT)));
    let visual = row()
        .key("api-delete-consent")
        .min_h(32.0)
        .items_center()
        .gap(8.0)
        .child(mark)
        .child(
            label(&title, 12.0, 550.0, TEXT)
                .key("api-delete-consent-label")
                .grow(1.0)
                .min_w(0.0)
                .wrap(),
        );
    rune_kit::headless::Checkbox::new(checked, visual)
        .label(title)
        .disabled(!live(s))
        .on_toggle(move |s: &mut State| s.api_toggle_delete_confirmation(scope, id, checked))
        .build()
}

fn confirmation(s: &State) -> Option<El> {
    let scope = s.api_action_scope();
    if let Some(id) = s.api_workspace_read().delete() {
        let name = s
            .api_workspace_read()
            .preset_cards()
            .find(|p| p.id == id)?
            .name
            .to_owned();
        let consent = s.api_delete_requires_consent(id);
        let details = s.api_deletion_details(id)?;
        return Some(
            sk::card("api-delete-confirm", 16.0, 12.0)
                .grow(1.0)
                .min_h(0.0)
                .child(label(s.t(tr::api_delete_confirm()), 14.0, 600.0, TEXT).wrap())
                .child(
                    col()
                        .key("api-delete-impact")
                        .grow(1.0)
                        .min_h(0.0)
                        .w_full()
                        .gap(10.0)
                        .scroll(ScrollSpec::default())
                        .child(label(name, 16.0, 650.0, ACCENT).wrap())
                        .children((!details.is_empty()).then(|| sk::ink(details).wrap())),
                )
                .children(consent.then(|| delete_consent(s, scope, id)))
                .child(
                    row()
                        .gap(8.0)
                        .child(
                            sk::button_enabled(
                                "api-delete-yes",
                                s.t(tr::api_delete()),
                                None,
                                false,
                                live(s) && (!consent || s.api_workspace_read().delete_checked()),
                                std::convert::identity,
                            )
                            .on_press(move |s: &mut State| s.api_confirm_delete(scope, id))
                            .build(),
                        )
                        .child(
                            sk::button(
                                "api-delete-no",
                                s.t(tr::api_cancel()),
                                None,
                                false,
                                std::convert::identity,
                            )
                            .on_press(move |s: &mut State| s.api_cancel_delete(scope, id))
                            .build(),
                        ),
                ),
        );
    }
    None
}

fn switch_dialog(s: &State, layer: &mut Vec<El>) {
    let workspace = s.api_workspace_read();
    let Some(target) = workspace.target() else {
        return;
    };
    let scope = s.api_action_scope();
    let title = workspace
        .preset_cards()
        .find(|p| Some(p.id) == workspace.selected)
        .map(|p| p.name.to_owned())
        .unwrap_or_else(|| s.t(tr::api_fallback_preset()));
    let panel = col()
        .key("api-unsaved-confirm")
        .w_full()
        .max_w(540.0)
        .radius(14.0)
        .fill(c(BACKGROUND))
        .border(1.0, c(SETTINGS_BORDER))
        .padding(22.0)
        .gap(14.0)
        .child(label(title, 16.0, 700.0, TEXT).wrap())
        .child(sk::ink(s.t(tr::api_unsaved())).wrap())
        .child(
            row()
                .gap(8.0)
                .child(
                    sk::button_enabled(
                        "api-save-switch",
                        s.t(tr::api_save_switch()),
                        None,
                        true,
                        live(s) && s.api_workspace_read().can_save(),
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State| s.api_switch_at(scope, target, true))
                    .build(),
                )
                .child(
                    sk::button_enabled(
                        "api-discard-switch",
                        s.t(tr::api_discard_switch()),
                        None,
                        false,
                        !s.api_workspace_read().busy,
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State| s.api_switch_at(scope, target, false))
                    .build(),
                )
                .child(
                    sk::button_enabled(
                        "api-switch-cancel",
                        s.t(tr::api_cancel()),
                        None,
                        false,
                        !s.api_workspace_read().busy,
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State| s.api_cancel_switch(scope, target))
                    .build(),
                ),
        )
        .modal(false, move |s: &mut State| {
            s.api_cancel_switch(scope, target)
        });
    layer.push(
        el().key("api-unsaved-scrim")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .fill(sk::form_kit().c.scrim)
            .a11y_hidden(),
    );
    layer.push(
        col()
            .key("api-unsaved-layer")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .padding(16.0)
            .center()
            .child(panel),
    );
}
fn editor(s: &State, layer: &mut Vec<El>) -> El {
    let wide = rune::memo::layout_with("api-editor", |r| r[2] >= 720.0).unwrap_or(false);
    let mut editor = col()
        .key("api-editor")
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .h_full()
        .gap(14.0);
    if s.api_workspace_read().selected.is_none() {
        return editor.child(
            sk::card("api-empty-editor", 16.0, 12.0)
                .grow(1.0)
                .min_h(0.0)
                .center()
                .child(sk::glyph('\u{f1e6}', 28.0, MUTED))
                .child(label(s.t(tr::api_choose()), 14.0, 400.0, MUTED))
                .child(sk::hint(s.t(tr::api_choose_hint()))),
        );
    }
    if let Some(prompt) = confirmation(s) {
        return editor.child(prompt);
    }
    editor = editor.child(header(s, wide));
    editor.child(
        col()
            .key("api-editor-panel")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .radius(12.0)
            .clip_rounded(12.0)
            .fill(c(SETTINGS_PANEL))
            .border(1.0, c(SETTINGS_BORDER))
            .padding(1.0)
            .gap(0.0)
            .child(tabs(s))
            .child(
                col()
                    .key(if s.api_workspace_read().generation {
                        "api-generation-scroll"
                    } else {
                        "api-connection-scroll"
                    })
                    .role("tabpanel")
                    .labelled_by(if s.api_workspace_read().generation {
                        "api-tab-generation"
                    } else {
                        "api-tab-connection"
                    })
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .scroll(ScrollSpec::default())
                    .child(if s.api_workspace_read().generation {
                        generation(s, wide, layer)
                    } else {
                        connection(s, layer)
                    }),
            ),
    )
}
pub fn view(s: &State, layer: &mut Vec<El>) -> El {
    super::super::api_models::view(s, layer);
    super::super::api_parameters::dialog(s, layer);
    super::api_pipeline::view(s, layer);
    let nav = s.navigation_epoch();
    let first = sidebar(s, layer);
    let second = editor(s, layer);
    switch_dialog(s, layer);
    rune_kit::SplitPane::horizontal(s.api_workspace_read().sidebar_ratio, first, second)
        .key("api-workspace")
        .handle_key("api-splitter")
        .min_sizes(310.0, 440.0)
        .divider_width(9.0)
        .handle_size(9.0)
        .divider_color(rune::Color::TRANSPARENT)
        .active_color(c(SETTINGS_BUTTON_HOVER))
        .label(if s.locale.as_str() == "ru" {
            "Изменить ширину панелей"
        } else {
            "Resize panels"
        })
        .tab_stop(true)
        .on_change(move |s: &mut State, ratio| s.api_resize_at(nav, ratio))
        .build(&sk::form_kit())
        .grow(1.0)
}
